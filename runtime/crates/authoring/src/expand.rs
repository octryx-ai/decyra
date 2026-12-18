//! Processors become the flat steps of today's pipeline. Order is
//! execution: every step waits for the one before it (`after`); the lanes
//! of a `branch` start together after the step before the branch, and the
//! step after it waits for the end of every lane. Conditions become the
//! `if` of each step they cover. Resources are inlined with their step
//! names; their label becomes the step's `part`. Each step carries where it
//! was written (`authoredAt`): file, line, column, stream and resources.

use std::collections::{BTreeMap, BTreeSet};

use decyra_model::Code;
use serde_json::{Map, Value, json};

use crate::fields::Problems;
use crate::library::Library;
use crate::procs::{Kind, Proc};
use crate::server::Server;
use crate::shared::Root;
use crate::source::Src;

/// One compiled step.
pub(crate) struct Flat {
    pub block: String,
    pub body: Map<String, Value>,
    pub name: String,
    pub src: Src,
    /// The branch lanes it is in: (branch, lane), outermost first.
    pub lanes: Vec<(usize, usize)>,
}

/// Where a processor sits: conditions, resources, part and lanes.
#[derive(Clone, Default)]
pub(crate) struct Ctx {
    pub conds: Vec<String>,
    pub trail: Vec<String>,
    pub part: Option<String>,
    pub lanes: Vec<(usize, usize)>,
    /// The `section:` of the processor it is in, if one says.
    pub section: Option<String>,
}

pub(crate) struct Expander<'a> {
    pub lib: &'a Library,
    pub server: Option<&'a Server>,
    pub root: &'a Root,
    pub stream: String,
    pub out: Vec<Flat>,
    /// The steps the next step waits for.
    pub frontier: Vec<String>,
    /// Script resources by name → file, where first used.
    pub scripts: crate::out_stream::Scripts,
    /// Parts (resource label, title, section) in order of first use.
    pub parts: Vec<(String, Option<String>, Option<String>)>,
    pub problems: Problems,
    /// Steps of library formula sets: (step, set).
    pub sets: Vec<(String, String)>,
    /// The resource uses with `prefix` or `bind` being expanded, outermost first.
    pub scopes: Vec<crate::resource_use::Scope>,
    branches: usize,
}

impl<'a> Expander<'a> {
    pub fn new(lib: &'a Library, server: Option<&'a Server>, root: &'a Root, stream: &str) -> Self {
        Self {
            lib,
            server,
            root,
            stream: stream.to_owned(),
            out: Vec::new(),
            frontier: Vec::new(),
            scripts: BTreeMap::new(),
            parts: Vec::new(),
            problems: Vec::new(),
            sets: Vec::new(),
            scopes: Vec::new(),
            branches: 0,
        }
    }

    pub fn procs(&mut self, procs: &[Proc], cx: &Ctx) {
        for proc in procs {
            self.proc(proc, cx);
        }
    }

    fn proc(&mut self, proc: &Proc, cx: &Ctx) {
        let mut cx = cx.clone();
        cx.section = proc.section.clone().or_else(|| cx.section.take());
        let when = proc.when.as_ref().map(|w| self.rename_condition(w));
        cx.conds.extend(when.map(|w| format!("({w})")));
        match &proc.kind {
            Kind::Resource { label, version } => {
                let using = proc.using.as_ref();
                self.resource(label, version.as_deref(), using, &proc.src, &cx);
            }
            Kind::Script { file, name, extra } => {
                self.script(file, name.as_deref(), extra, &proc.src, &cx);
            }
            Kind::Block {
                block,
                body,
                library: Some(name),
            } if block.split('@').next() == Some("rhai") => {
                self.library_rhai(name, body, &proc.src, &cx);
            }
            Kind::Block { block, body, .. } => {
                if let Some(body) = self.block_body(block, body, &proc.src) {
                    self.emit(block, body, &proc.src, &cx, None);
                }
            }
            Kind::Branch(lanes) => self.branch(lanes, &cx),
            Kind::If {
                when,
                then,
                otherwise,
            } => {
                let when = self.rename_condition(when);
                self.procs(then, &with(&cx, format!("({when})")));
                self.procs(otherwise, &with(&cx, format!("!({when})")));
            }
            Kind::Switch(cases) => self.switch(cases, &cx),
            Kind::FormulaSet { set, settings } => {
                self.formula_set(set, settings, &proc.src, &cx);
            }
        }
    }

    /// Case `i` runs when its check holds and no earlier one did.
    fn switch(&mut self, cases: &[crate::procs::Case], cx: &Ctx) {
        let mut before: Vec<String> = Vec::new();
        for case in cases {
            let check = case.check.as_ref().map(|c| self.rename_condition(c));
            let mut inner = cx.clone();
            inner.conds.extend(before.iter().map(|c| format!("!({c})")));
            inner.conds.extend(check.as_ref().map(|c| format!("({c})")));
            self.procs(&case.procs, &inner);
            before.extend(check);
        }
    }

    fn branch(&mut self, lanes: &[Vec<Proc>], cx: &Ctx) {
        let id = self.branches;
        self.branches += 1;
        let start = self.frontier.clone();
        let mut ends: Vec<String> = Vec::new();
        for (i, lane) in lanes.iter().enumerate() {
            self.frontier.clone_from(&start);
            let mut inner = cx.clone();
            inner.lanes.push((id, i));
            self.procs(lane, &inner);
            for name in &self.frontier {
                if !ends.contains(name) {
                    ends.push(name.clone());
                }
            }
        }
        self.frontier = if ends.is_empty() { start } else { ends };
    }

    /// Appends one step: its condition, order, part and source.
    pub fn emit(
        &mut self,
        block: &str,
        mut body: Map<String, Value>,
        src: &Src,
        cx: &Ctx,
        script: Option<&str>,
    ) {
        let base = block.split('@').next().unwrap_or_default();
        if base == "formula"
            && let Err(e) = crate::type_catalogs::resolve(self.lib, &mut body)
        {
            self.problems.push(src.problem(Code::UnknownResource, e));
        }
        if !self.scopes.is_empty() {
            self.rename_step(base, &mut body, script, src);
        }
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(base)
            .to_owned();
        self.settle(&mut body, src, cx);
        self.check_lanes(base, &name, &body, script, src, cx);
        self.out.push(Flat {
            block: block.to_owned(),
            body,
            name: name.clone(),
            src: src.clone(),
            lanes: cx.lanes.clone(),
        });
        self.frontier = vec![name];
    }

    /// The step's condition, order (`after`), part and source.
    fn settle(&self, body: &mut Map<String, Value>, src: &Src, cx: &Ctx) {
        let mut conds = cx.conds.clone();
        if let Some(own) = body.remove("if").as_ref().and_then(Value::as_str) {
            conds.push(format!("({own})"));
        }
        if !conds.is_empty() {
            body.insert("if".into(), json!(conds.join(" && ")));
        }
        let mut after: Vec<Value> = (body.remove("after"))
            .and_then(|a| a.as_array().cloned())
            .unwrap_or_default();
        after.extend(self.frontier.iter().map(|n| json!(n)));
        if !after.is_empty() {
            body.insert("after".into(), Value::Array(after));
        }
        if let Some(part) = &cx.part {
            body.entry("part").or_insert_with(|| json!(part));
        }
        let path: Vec<&str> = std::iter::once(self.stream.as_str())
            .chain(cx.trail.iter().map(String::as_str))
            .collect();
        let (file, line, column) = (&src.file, src.line, src.column);
        let authored = format!("{file}:{line}:{column} {}", path.join("/"));
        body.insert("authoredAt".into(), json!(authored));
        // A formula step of a closed unit compiles against that unit's own
        // functions (`library::effective`); a map/data step needs no scope.
        if body.contains_key("set") || body.contains_key("formula") {
            let dir = src.file.rsplit_once('/').map_or("", |(d, _)| d);
            if self.lib.unit_dirs.contains(dir) {
                body.insert("unit".into(), json!(dir));
            }
        }
    }

    /// A step in a lane may not read what a parallel lane writes.
    fn check_lanes(
        &mut self,
        base: &str,
        name: &str,
        body: &Map<String, Value>,
        script: Option<&str>,
        src: &Src,
        cx: &Ctx,
    ) {
        if cx.lanes.is_empty() {
            return;
        }
        let mut reads = BTreeSet::new();
        crate::reads::of_step(base, &Value::Object(body.clone()), &mut reads);
        if let Some(text) = script {
            crate::reads::of_script(text, &mut reads);
        }
        let parallel =
            (self.out.iter()).find(|f| reads.contains(&f.name) && !compatible(&f.lanes, &cx.lanes));
        if let Some(other) = parallel {
            let message = format!(
                "'{name}' reads '{}', which a parallel lane of the branch writes",
                other.name
            );
            self.problems.push(src.problem(Code::LaneRead, message));
        }
    }

    /// True when `name` was written before, outside a parallel lane.
    pub fn available(&self, name: &str, cx: &Ctx) -> bool {
        decyra_model::steps::ROOTS.contains(&name)
            || (self.out.iter()).any(|f| f.name == name && compatible(&f.lanes, &cx.lanes))
    }
}

fn with(cx: &Ctx, cond: String) -> Ctx {
    let mut inner = cx.clone();
    inner.conds.push(cond);
    inner
}

/// False when two lane paths part in the same branch.
fn compatible(a: &[(usize, usize)], b: &[(usize, usize)]) -> bool {
    for (x, y) in a.iter().zip(b) {
        if x.0 != y.0 {
            return true;
        }
        if x.1 != y.1 {
            return false;
        }
    }
    true
}
