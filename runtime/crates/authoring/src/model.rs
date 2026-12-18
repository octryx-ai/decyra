//! The stream model for flow charts: per stream a tree of its input,
//! processors (resources expanded as children, branch lanes, conditions),
//! response and what runs after it, each node with its level, the fields
//! it reads and writes and where it is written. JSON shape:
//! `docs/concepts/authoring-form.md`, "Stream-Modell".

use std::collections::BTreeSet;
use std::path::Path;

use decyra_model::Diagnostic;
use serde_json::{Map, Value, json};

use crate::compile::{Parsed, parse};
use crate::library::Library;
use crate::out_stream::{Env, expand};
use crate::procs::{Kind, Proc};
use crate::source::Src;
use crate::stream::Stream;

/// Keys whose value names a datasource, file or model: the step does I/O.
const IO_KEYS: [&str; 9] = [
    "datasourceRef",
    "source",
    "file",
    "files",
    "dir",
    "model",
    "packages",
    "queueUrl",
    "url",
];

/// What tells the level of a step apart beyond its block name.
pub(crate) struct Levels {
    /// Blocks of the solution (`kind: Block`) and plugin prefixes.
    pub units: BTreeSet<String>,
}

impl Levels {
    /// `script`, `formula`, `rule`, `unit`, `io` or `form`.
    pub fn of(&self, block: &str, body: &Value) -> &'static str {
        let base = block.split('@').next().unwrap_or_default();
        match base {
            "rhai" => "script",
            "formula" => "formula",
            "rules" | "rule_set_info" => "rule",
            "data" => "io",
            _ if self.units.contains(base)
                || self
                    .units
                    .iter()
                    .any(|u| base.starts_with(&format!("{u}_"))) =>
            {
                "unit"
            }
            _ if IO_KEYS.iter().any(|k| body.get(*k).is_some()) => "io",
            _ => "form",
        }
    }
}

pub(crate) struct Walk<'a> {
    pub lib: &'a Library,
    pub levels: &'a Levels,
    /// Every field the stream writes, with `event` and `meta`.
    pub fields: BTreeSet<String>,
    pub root: &'a crate::shared::Root,
    /// What profile steps resolve their types against.
    pub known: &'a crate::producers::Known<'a>,
    /// The steps of the stream by name.
    pub scope: crate::producers::Scope,
}

/// The model of stream `name`, or `None` when there is no such stream.
pub fn stream_model(root: &Path, name: &str) -> Result<Option<Value>, Vec<Diagnostic>> {
    let mut problems = Vec::new();
    let parsed = parse(root, &mut problems)?;
    let Some(stream) = parsed.streams.iter().find(|s| s.name == name) else {
        return Ok(None);
    };
    let levels = crate::overview::levels(&parsed);
    Ok(Some(one(stream, &parsed, &levels, problems)))
}

fn one(stream: &Stream, parsed: &Parsed, levels: &Levels, mut problems: Vec<Diagnostic>) -> Value {
    let env = Env {
        lib: &parsed.library,
        server: parsed.server.as_ref(),
        root: &parsed.root,
        cases: &parsed.tree.cases,
    };
    let x = expand(stream, &env);
    problems.extend(x.problems.iter().cloned());
    let mut fields: BTreeSet<String> = x.out.iter().map(|f| f.name.clone()).collect();
    fields.extend(decyra_model::steps::ROOTS.map(str::to_owned));
    let known = crate::producers::Known::new(parsed);
    let mut scope = crate::producers::Scope::new();
    known.of_procs(&stream.procs, &mut scope, &mut Vec::new());
    known.of_procs(&stream.after, &mut scope, &mut Vec::new());
    let walk = Walk {
        lib: &parsed.library,
        levels,
        fields,
        root: &parsed.root,
        known: &known,
        scope,
    };
    let roles = crate::overview::roles_of(parsed, &stream.name);
    let respond = stream.respond.as_ref().map(|(r, src)| {
        json!({"status": r.get("status").cloned().unwrap_or(json!(200)), "body": r.get("body"), "source": src})
    });
    json!({
        "name": stream.name, "title": stream.title, "source": stream.src, "roles": roles,
        "input": input(stream, parsed),
        "processors": crate::tree::sections(walk.list(&stream.procs, &[])),
        "output": {"syncResponse": respond, "afterResponse": crate::tree::sections(walk.list(&stream.after, &[]))},
        "steps": x.out.len(),
        "problems": problems.iter().map(crate::overview::problem).collect::<Vec<_>>(),
    })
}

fn input(stream: &Stream, parsed: &Parsed) -> Value {
    let input = &stream.input;
    let server = parsed.server.as_ref().and_then(|s| s.limits.budget);
    let budget = input.budget_ms.or(server);
    let spec = &input.spec;
    let contract = spec
        .get("input")
        .cloned()
        .or_else(|| spec.get("inputRef").map(|r| json!({"like": r})));
    let script = (spec.get("fallbackResponse"))
        .and_then(|f| f.pointer("/script/file"))
        .and_then(Value::as_str);
    let fallback = match script {
        Some(file) => json!(format!("script {file}")),
        None => json!(spec.contains_key("fallbackResponse") || spec.contains_key("fallbackRef")),
    };
    json!({"trigger": input.trigger, "summary": input.summary, "budgetMs": budget, "fallback": fallback,
           "contract": contract, "runs": input.feed_else, "source": input.src,
           "routes": crate::overview::routes(input), "answersAt": crate::overview::answers_at(parsed, stream),
           "background": spec.get("background")})
}

impl Walk<'_> {
    pub fn list(&self, procs: &[Proc], trail: &[String]) -> Vec<Value> {
        procs.iter().filter_map(|p| self.node(p, trail)).collect()
    }

    fn node(&self, proc: &Proc, trail: &[String]) -> Option<Value> {
        let mut node = match &proc.kind {
            Kind::Resource { label, version } => self.resource(label, version.as_deref(), trail)?,
            Kind::Script { file, name, extra } => self.script(file, name.as_deref(), extra),
            Kind::FormulaSet { set, settings } => self.formula_set(set, settings),
            Kind::Block { block, body, .. } => self.step(block, body),
            Kind::Branch(lanes) => {
                let lanes: Vec<Vec<Value>> =
                    lanes.iter().map(|lane| self.list(lane, trail)).collect();
                json!({"kind": "branch", "lanes": lanes})
            }
            Kind::If {
                when,
                then,
                otherwise,
            } => {
                json!({"kind": "condition", "if": when, "then": self.list(then, trail), "else": self.list(otherwise, trail)})
            }
            Kind::Switch(cases) => {
                let cases: Vec<Value> = (cases.iter())
                    .map(|c| json!({"check": c.check, "processors": self.list(&c.procs, trail)}))
                    .collect();
                json!({"kind": "switch", "cases": cases})
            }
        };
        node["source"] = json!(proc.src);
        if let Some(how) = &proc.using {
            // The children keep the resource's own names; the steps get these.
            node["prefix"] = json!(how.prefix);
            node["bind"] = json!(how.bind);
        }
        if let Some(section) = &proc.section {
            node["section"] = json!(section);
        }
        if let Some(when) = &proc.when {
            node["if"] = json!(when);
        }
        Some(node)
    }

    fn step(&self, block: &str, body: &Value) -> Value {
        let base = block.split('@').next().unwrap_or_default();
        let name = body.get("name").and_then(Value::as_str).unwrap_or(base);
        let name = if let Value::String(data) = body {
            data.as_str()
        } else {
            name
        };
        let reads = self.reads(name, base, body, None);
        let profiles = crate::profiles::of_step(block, body, self.known, &self.scope);
        let profiles: Vec<Value> = profiles.iter().map(crate::profiles::Touch::json).collect();
        let mut node = json!({"kind": "step", "name": name, "block": block, "level": self.levels.of(block, body),
                              "reads": reads, "writes": [name], "profiles": profiles});
        if let Some(when) = body.get("if") {
            node["if"] = when.clone();
        }
        if base == crate::map_step::MAP {
            node["fields"] = crate::map_step::fields(body);
        }
        node
    }

    /// `formula: <name>`: a formula step with the set's settings, then the
    /// call's own.
    fn formula_set(&self, name: &str, call: &Map<String, Value>) -> Value {
        let found = self.lib.formula_sets.iter().find(|s| s.name == name);
        let mut body = found
            .and_then(|s| s.value.as_object().cloned())
            .unwrap_or_default();
        body.extend(call.clone());
        body.entry("name").or_insert_with(|| json!(name));
        let mut node = self.step("formula", &Value::Object(body));
        node["set"] = json!(name);
        node
    }

    fn script(&self, file: &str, name: Option<&str>, extra: &Map<String, Value>) -> Value {
        let stem = file
            .rsplit('/')
            .next()
            .unwrap_or(file)
            .trim_end_matches(".rhai");
        let name = name.unwrap_or(stem);
        let text = std::fs::read_to_string(self.root.join(file)).ok();
        let reads = self.reads(name, "rhai", &Value::Object(extra.clone()), text.as_deref());
        json!({"kind": "step", "name": name, "block": "rhai", "level": "script", "file": file,
               "reads": reads, "writes": [name], "profiles": []})
    }

    fn resource(&self, label: &str, version: Option<&str>, trail: &[String]) -> Option<Value> {
        let resource = self.lib.find(label, version).ok()?;
        let key = resource.key();
        if trail.contains(&key) {
            return None;
        }
        let inner: Vec<String> = trail.iter().cloned().chain([key]).collect();
        let children = crate::tree::within(
            self.list(&resource.procs, &inner),
            resource.section.as_ref(),
        );
        let (reads, writes) = crate::tree::derived(&children);
        let profiles = crate::tree::profiles(&children);
        Some(json!({
            "kind": "resource", "name": resource.label, "version": resource.version, "title": resource.title,
            "library": resource.library, "definedAt": resource.src, "section": resource.section,
            "reads": resource.reads.clone().map_or(reads, |r| r.into_iter().collect()),
            "writes": resource.writes.clone().map_or(writes, |w| w.into_iter().collect()),
            "steps": crate::tree::count(&children), "profiles": profiles, "children": children,
        }))
    }

    /// The stream's fields a step reads (its settings, its script; for a
    /// `map` step its sources and templates).
    fn reads(&self, name: &str, base: &str, body: &Value, script: Option<&str>) -> Vec<String> {
        let mut found = BTreeSet::new();
        crate::reads::of_step(base, body, &mut found);
        if let Some(text) = script {
            crate::reads::of_script(text, &mut found);
        }
        (found.into_iter())
            .filter(|n| n != name && self.fields.contains(n))
            .collect()
    }
}

/// For lists: where something is written.
pub(crate) fn place(src: &Src) -> Value {
    json!({"file": src.file, "line": src.line})
}
