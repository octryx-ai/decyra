//! The processors that become steps through the library or `server.yaml`:
//! resources (inlined, with their declared reads and writes checked),
//! scripts (a `kind: Script` plus a `rhai` step) and the short forms of
//! built-in blocks (`data: <name>`, `rules: {set: <name>, …}`, `formula:
//! <name>` for a formula set of the library).

use serde_json::{Map, Value, json};

use decyra_model::Code;

use crate::expand::{Ctx, Expander};
use crate::library::Resource;
use crate::source::Src;

impl Expander<'_> {
    pub(crate) fn resource(
        &mut self,
        label: &str,
        version: Option<&str>,
        using: Option<&crate::resource_use::Use>,
        src: &Src,
        cx: &Ctx,
    ) {
        let resource = match self.lib.find(label, version) {
            Ok(resource) => resource,
            Err(message) => {
                self.problems
                    .push(src.problem(Code::UnknownResource, message));
                return;
            }
        };
        let key = resource.key();
        if cx.trail.contains(&key) {
            let message = format!(
                "resource '{key}' calls itself (through {})",
                cx.trail.join(" > ")
            );
            self.problems.push(src.problem(Code::Authoring, message));
            return;
        }
        if let Some(how) = using {
            (self.scopes).push(crate::resource_use::Scope::new(how, key.clone(), src));
        }
        self.check_reads(resource, src, cx);
        let mut inner = cx.clone();
        inner.trail.push(key);
        if inner.part.is_none() {
            inner.part = Some(resource.label.clone());
            if !self.parts.iter().any(|(name, ..)| *name == resource.label) {
                let section = cx.section.clone().or_else(|| resource.section.clone());
                (self.parts).push((resource.label.clone(), resource.title.clone(), section));
            }
        }
        let start = self.out.len();
        self.procs(&resource.procs, &inner);
        self.check_writes(resource, start);
        if using.is_some() {
            self.close_use(src);
        }
    }

    fn check_reads(&mut self, resource: &Resource, src: &Src, cx: &Ctx) {
        for written in resource.reads.iter().flatten() {
            let read = &self.renamed(written).unwrap_or_else(|| written.clone());
            if !self.available(read, cx) {
                let message = format!(
                    "resource '{}' reads '{read}', which no earlier processor writes",
                    resource.key()
                );
                self.problems.push(src.problem(Code::UnmetRead, message));
            }
        }
    }

    fn check_writes(&mut self, resource: &Resource, start: usize) {
        for written in resource.writes.iter().flatten() {
            let write = &self.renamed(written).unwrap_or_else(|| written.clone());
            if !self.out[start..].iter().any(|f| f.name == *write) {
                let message = format!(
                    "resource '{}' declares that it writes '{write}', but none of its processors does",
                    resource.key()
                );
                self.problems
                    .push(resource.src.problem(Code::Authoring, message));
            }
        }
    }

    pub(crate) fn script(
        &mut self,
        file: &str,
        name: Option<&str>,
        extra: &Map<String, Value>,
        src: &Src,
        cx: &Ctx,
    ) {
        let Some(script) = script_name(file) else {
            let message = format!(
                "script '{file}': expected a path of a-z, 0-9, '-', '_', '/' ending in .rhai"
            );
            self.problems.push(src.problem(Code::Authoring, message));
            return;
        };
        let Ok(text) = std::fs::read_to_string(self.root.join(file)) else {
            let message = format!("script '{file}' is not in the solution");
            self.problems.push(src.problem(Code::MissingFile, message));
            return;
        };
        (self.scripts.entry(script.clone())).or_insert_with(|| (file.to_owned(), src.clone()));
        let stem = file
            .rsplit('/')
            .next()
            .unwrap_or(file)
            .trim_end_matches(".rhai");
        let mut body = extra.clone();
        body.insert("name".into(), json!(name.unwrap_or(stem)));
        body.insert("scriptRef".into(), json!(script));
        self.emit("rhai", body, src, cx, Some(&text));
    }

    /// `formula: <name>`: the `formula` block with the named set's settings,
    /// then the call's own (`name`, `bind`, `if`).
    pub(crate) fn formula_set(
        &mut self,
        name: &str,
        call: &Map<String, Value>,
        src: &Src,
        cx: &Ctx,
    ) {
        let Some(set) = self.lib.formula_sets.iter().find(|s| s.name == name) else {
            let message = format!("no formula set '{name}' in the library (formula_sets:)");
            self.problems
                .push(src.problem(Code::UnknownResource, message));
            return;
        };
        let mut body = set.value.as_object().cloned().unwrap_or_default();
        body.extend(call.clone());
        body.entry("name").or_insert_with(|| json!(name));
        self.emit("formula", body, src, cx, None);
        let step = self
            .frontier
            .first()
            .cloned()
            .unwrap_or_else(|| name.to_owned());
        self.sets.push((step, name.to_owned()));
    }

    /// The settings of a built-in block; the short forms take their values
    /// from `server.yaml`.
    pub(crate) fn block_body(
        &mut self,
        block: &str,
        body: &Value,
        src: &Src,
    ) -> Option<Map<String, Value>> {
        match (block, body) {
            (_, Value::Null) => Some(Map::new()),
            ("data", Value::String(name)) => {
                let file = self.server.and_then(|s| s.data_file(name));
                let Some(file) = file else {
                    let message = format!("data '{name}' is not declared in server.yaml (data:)");
                    self.problems.push(src.problem(Code::MissingRef, message));
                    return None;
                };
                Some(Map::from_iter([
                    ("name".into(), json!(name)),
                    ("file".into(), json!(file)),
                ]))
            }
            ("rules", Value::Object(settings)) if settings.contains_key("set") => {
                self.rule_set(settings, src)
            }
            (_, Value::Object(settings)) => Some(settings.clone()),
            _ => {
                let message = format!("{block}: expected its settings as a mapping");
                self.problems.push(src.problem(Code::Authoring, message));
                None
            }
        }
    }

    /// `rules: {set: <name>, …}`: the rule set's settings from server.yaml,
    /// then the step's own.
    fn rule_set(&mut self, settings: &Map<String, Value>, src: &Src) -> Option<Map<String, Value>> {
        let name = settings
            .get("set")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(declared) = self.server.and_then(|s| s.rule_set(name)) else {
            let message = format!("rule set '{name}' is not declared in server.yaml (rules:)");
            self.problems.push(src.problem(Code::MissingRef, message));
            return None;
        };
        let mut body = declared.clone();
        body.entry("name").or_insert_with(|| json!(name));
        for (key, value) in settings.iter().filter(|(k, _)| k.as_str() != "set") {
            body.insert(key.clone(), value.clone());
        }
        Some(body)
    }
}

/// The `kind: Script` name of a script file: its path without `.rhai`,
/// `/` as `-` (`prepare/enrich.rhai` → `prepare-enrich`).
pub(crate) fn script_name(file: &str) -> Option<String> {
    let name = file.strip_suffix(".rhai")?.replace('/', "-");
    crate::fields::is_name(&name).then_some(name)
}
