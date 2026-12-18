//! Where the library blocks are used: steps that call one (`block:
//! <name>`, in streams and the resources they call), and literal calls by
//! name (`BLOCK("<name>", …)`) in steps, formula sets, other library
//! blocks and the copied scripts and documents.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::calls::{names, text};
use crate::compile::Parsed;
use crate::model::place;
use crate::procs::{Kind, Proc};

/// Library block name → where it is used.
pub(crate) fn uses(parsed: &Parsed) -> BTreeMap<String, Vec<Value>> {
    let mut walk = Walk {
        parsed,
        stream: String::new(),
        found: BTreeMap::new(),
    };
    for stream in &parsed.streams {
        walk.stream.clone_from(&stream.name);
        walk.list(&stream.procs, &[]);
        walk.list(&stream.after, &[]);
    }
    let mut found = walk.found;
    let library = &parsed.library;
    for set in &library.formula_sets {
        let at = json!({"formulaSet": set.name, "file": set.src.file, "line": set.src.line});
        add(&mut found, &set.value.to_string(), &at);
    }
    for def in &library.defs {
        let at = json!({"block": def.name, "file": def.src.file, "line": def.src.line});
        add(
            &mut found,
            &Value::Object(def.settings.clone()).to_string(),
            &at,
        );
    }
    for file in &parsed.tree.others {
        if let Some(text) = text(parsed, file) {
            add(&mut found, &text, &json!({"file": file}));
        }
    }
    found
}

/// The library blocks with where they are used.
pub(crate) fn overview(parsed: &Parsed) -> Vec<Value> {
    let found = uses(parsed);
    (parsed.library.defs.iter())
        .map(|d| {
            let used = found.get(&d.name).cloned().unwrap_or_default();
            json!({"name": d.name, "block": d.block, "settings": d.settings, "source": place(&d.src),
                   "unused": used.is_empty(), "usedBy": used})
        })
        .collect()
}

/// Every library block `text` calls by name is used at `at`.
fn add(found: &mut BTreeMap<String, Vec<Value>>, text: &str, at: &Value) {
    let mut called = BTreeSet::new();
    names(text, &mut called);
    for name in called {
        found.entry(name).or_default().push(at.clone());
    }
}

struct Walk<'a> {
    parsed: &'a Parsed,
    stream: String,
    found: BTreeMap<String, Vec<Value>>,
}

impl Walk<'_> {
    fn list(&mut self, procs: &[Proc], trail: &[String]) {
        for proc in procs {
            match &proc.kind {
                Kind::Block { body, library, .. } => {
                    let (file, line) = (&proc.src.file, proc.src.line);
                    let at = json!({"stream": self.stream, "file": file, "line": line, "step": body.get("name")});
                    if let Some(name) = library {
                        self.found.entry(name.clone()).or_default().push(at.clone());
                    }
                    add(&mut self.found, &body.to_string(), &at);
                }
                Kind::Resource { label, version } => {
                    let found = self.parsed.library.find(label, version.as_deref());
                    let Ok(resource) = found else { continue };
                    let key = resource.key();
                    if !trail.contains(&key) {
                        let inner: Vec<String> = trail.iter().cloned().chain([key]).collect();
                        self.list(&resource.procs, &inner);
                    }
                }
                Kind::Branch(lanes) => lanes.iter().for_each(|lane| self.list(lane, trail)),
                Kind::If {
                    then, otherwise, ..
                } => {
                    self.list(then, trail);
                    self.list(otherwise, trail);
                }
                Kind::Switch(cases) => cases.iter().for_each(|c| self.list(&c.procs, trail)),
                Kind::FormulaSet { .. } | Kind::Script { .. } => {}
            }
        }
    }
}
