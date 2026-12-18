//! A resource used under other names: `- resource: {use: label, prefix:
//! advice_, bind: {read: instead}, name: result}`. `name` is what its
//! result step is called instead of the label. `prefix` renames the resource's own
//! steps, so one stream can use it twice; `bind` makes what it reads of a
//! step read another one. Each step is renamed as it is emitted: its name,
//! the step names in its settings (`${…}` templates, conditions, value
//! references, `after`) and, for a formula step, through its `bind`, so
//! the formula texts stay as the library has them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use decyra_model::Code;
use decyra_model::steps::rewrite::{rename_expression, rename_template};
use decyra_model::steps::{formula_reads, split_reference};
use serde_json::{Map, Value, json};

use crate::expand::Expander;
use crate::source::Src;

mod call;
pub(crate) use call::parse;

/// How a resource is used: its steps' prefix and the reads bound.
#[derive(Clone, Default)]
pub(crate) struct Use {
    pub prefix: Option<String>,
    pub bind: BTreeMap<String, String>,
    /// The name of its result step (instead of the label).
    pub name: Option<String>,
}

/// One use being expanded: the names it gave so far and the binds used.
pub(crate) struct Scope {
    pub how: Use,
    /// Resource key and the call, for messages.
    pub resource: String,
    call: Src,
    /// A step's name inside the use → its name outside.
    own: BTreeMap<String, String>,
    used: RefCell<BTreeSet<String>>,
}

impl Scope {
    pub fn new(how: &Use, resource: String, call: &Src) -> Self {
        Self {
            how: how.clone(),
            resource,
            call: call.clone(),
            own: BTreeMap::new(),
            used: RefCell::default(),
        }
    }

    /// Bind keys nothing read, for the problem at the call.
    pub fn unused(&self) -> Vec<&String> {
        let used = self.used.borrow();
        self.how
            .bind
            .keys()
            .filter(|k| !used.contains(*k))
            .collect()
    }
}

/// Settings that name things other than steps read (as `crate::reads`).
const NAMES: [&str; 16] = [
    "name",
    "bindOptional",
    "part",
    "after",
    "authoredAt",
    "datasourceRef",
    "source",
    "file",
    "files",
    "dir",
    "model",
    "packages",
    "rules",
    "lists",
    "scriptRef",
    "bind",
];

impl Expander<'_> {
    /// The name `name` has outside the uses being expanded, if another.
    pub(crate) fn renamed(&self, name: &str) -> Option<String> {
        let mut current = name.to_owned();
        for scope in self.scopes.iter().rev() {
            if let Some(outer) = scope.own.get(&current) {
                current.clone_from(outer);
            } else if let Some(outer) = scope.how.bind.get(&current) {
                scope.used.borrow_mut().insert(current.clone());
                current.clone_from(outer);
            }
        }
        (current != name).then_some(current)
    }

    /// A step emitted inside a use: references and name renamed.
    pub(crate) fn rename_step(
        &mut self,
        base: &str,
        body: &mut Map<String, Value>,
        script: Option<&str>,
        src: &Src,
    ) {
        let skip: &[&str] = match base {
            "formula" => &["formula", "set"],
            crate::map_step::MAP => &["copy", "rename", "drop", "keep"],
            _ => &[],
        };
        for (key, value) in body.iter_mut() {
            if key == "if" {
                if let Value::String(text) = value {
                    *text = rename_expression(text, &|n| self.renamed(n)).0;
                }
            } else if !NAMES.contains(&key.as_str()) && !skip.contains(&key.as_str()) {
                self.rename_value(value);
            }
        }
        if let Some(Value::Array(after)) = body.get_mut("after") {
            for item in after.iter_mut() {
                let new = item.as_str().and_then(|n| self.renamed(n));
                *item = new.map_or_else(|| item.clone(), Value::String);
            }
        }
        if base == "formula" {
            self.bind_formula(body);
        }
        self.check_script(body, script, src);
        self.rename_own(base, body);
    }

    fn rename_value(&self, value: &mut Value) {
        match value {
            Value::String(text) if text.contains("${") => {
                *text = rename_template(text, &|n| self.renamed(n)).0;
            }
            Value::String(text) => {
                let root = split_reference(text).map(|(root, _)| root.to_owned());
                if let Some(new) = root.as_deref().and_then(|r| self.renamed(r)) {
                    let rest = text[root.unwrap_or_default().len()..].to_owned();
                    *text = new + &rest;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| self.rename_value(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.rename_value(v)),
            _ => {}
        }
    }

    /// A formula step's texts stay; its `bind` takes the new names.
    fn bind_formula(&self, body: &mut Map<String, Value>) {
        let mut bind = (body.get("bind").and_then(Value::as_object).cloned()).unwrap_or_default();
        let target = |n: &str| bind.get(n).and_then(Value::as_str).unwrap_or(n).to_owned();
        let mut texts = Vec::new();
        strings(body.get("formula"), &mut texts);
        strings(body.get("set"), &mut texts);
        let mut read = BTreeSet::new();
        for text in texts {
            read.extend(formula_reads(text, &|n| self.peek(&target(n))));
        }
        let changes: Vec<(String, String)> = (read.iter())
            .filter_map(|n| Some((n.clone(), self.renamed(&target(n))?)))
            .collect();
        for (name, new) in changes {
            bind.insert(name, json!(new));
        }
        if !bind.is_empty() {
            body.insert("bind".into(), Value::Object(bind));
        }
    }

    /// A condition of a processor inside a use, with the new names.
    pub(crate) fn rename_condition(&self, when: &str) -> String {
        if self.scopes.is_empty() {
            return when.to_owned();
        }
        rename_expression(when, &|n| self.renamed(n)).0
    }

    /// As `renamed`, without counting a bind as used.
    fn peek(&self, name: &str) -> bool {
        (self.scopes.iter()).any(|s| s.own.contains_key(name) || s.how.bind.contains_key(name))
    }

    /// A script names steps in its own code, which no use renames.
    fn check_script(&mut self, body: &Map<String, Value>, script: Option<&str>, src: &Src) {
        let Some(text) = script else {
            return;
        };
        let mut reads = BTreeSet::new();
        crate::reads::of_script(text, &mut reads);
        let step = body.get("name").and_then(Value::as_str).unwrap_or_default();
        if let Some(name) = reads.iter().find(|n| self.peek(n)) {
            let resource = &self.scopes[self.scopes.len() - 1].resource;
            let message = format!(
                "resource '{resource}' with prefix or bind: script step '{step}' reads '{name}' in its code, which the use renames"
            );
            self.problems.push(src.problem(Code::Authoring, message));
        }
    }

    /// The step's own name with the prefixes, innermost first.
    fn rename_own(&mut self, base: &str, body: &mut Map<String, Value>) {
        let name = (body.get("name").and_then(Value::as_str))
            .unwrap_or(base)
            .to_owned();
        let mut current = name.clone();
        let mut problems = Vec::new();
        for scope in self.scopes.iter_mut().rev() {
            if scope.how.bind.contains_key(&current) {
                scope.used.borrow_mut().insert(current.clone());
                let message = format!(
                    "bind '{current}': resource '{}' writes '{current}' itself",
                    scope.resource
                );
                problems.push(scope.call.problem(Code::Authoring, message));
            }
            let result = crate::steps::result_name(&scope.resource);
            if let Some(named) = scope.how.name.as_ref().filter(|_| current == result) {
                scope.own.insert(current.clone(), named.clone());
                current.clone_from(named);
            } else if let Some(prefix) = &scope.how.prefix {
                let outer = format!("{prefix}{current}");
                scope.own.insert(current, outer.clone());
                current = outer;
            }
        }
        if current != name && self.out.iter().any(|f| f.name == current) {
            let message = format!("prefix: step '{current}' exists already");
            let call = &self.scopes[self.scopes.len() - 1].call;
            problems.push(call.problem(Code::Authoring, message));
        }
        self.problems.extend(problems);
        if current != name {
            body.insert("name".into(), json!(current));
        }
    }

    /// Problems of a finished use: binds that nothing read.
    pub(crate) fn close_use(&mut self, src: &Src) {
        let Some(scope) = self.scopes.pop() else {
            return;
        };
        for key in scope.unused() {
            let message = format!(
                "bind '{key}': resource '{}' reads no step '{key}'",
                scope.resource
            );
            self.problems.push(src.problem(Code::Authoring, message));
        }
        let result = crate::steps::result_name(&scope.resource);
        if scope.how.name.is_some() && !scope.own.contains_key(&result) {
            let message = format!(
                "name: resource '{}' has no result step '{result}' to name",
                scope.resource
            );
            self.problems.push(src.problem(Code::Authoring, message));
        }
    }
}

fn strings<'v>(value: Option<&'v Value>, out: &mut Vec<&'v str>) {
    match value {
        Some(Value::String(text)) => out.push(text),
        Some(Value::Array(items)) => items.iter().for_each(|v| strings(Some(v), out)),
        Some(Value::Object(map)) => map.values().for_each(|v| strings(Some(v), out)),
        _ => {}
    }
}
