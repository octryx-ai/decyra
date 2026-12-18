//! What the pipelines of one stream use, for `crate::test_select`: the
//! blocks their steps call, the resources they insert (from `authoredAt`)
//! and the formula library functions their texts call, followed through
//! blocks, scripts, files the steps name and the functions' own bodies.

use std::collections::BTreeSet;

use decyra_model::Bundle;
use decyra_model::block::Implementation;
use decyra_model::pipeline::Node;
use serde_json::Value;

/// What the pipelines of a stream use, followed through blocks, scripts,
/// files their steps name and formula library functions.
pub(crate) struct Uses<'a> {
    bundle: &'a Bundle,
    blocks: BTreeSet<String>,
    functions: BTreeSet<String>,
    pub(crate) resource_suites: BTreeSet<String>,
    texts: Vec<String>,
}

impl<'a> Uses<'a> {
    pub(crate) fn of(bundle: &'a Bundle, pipelines: &BTreeSet<String>) -> Self {
        let mut uses = Self {
            bundle,
            blocks: BTreeSet::new(),
            functions: BTreeSet::new(),
            resource_suites: BTreeSet::new(),
            texts: Vec::new(),
        };
        for pipeline in pipelines.iter().filter_map(|p| bundle.pipelines.get(p)) {
            uses.nodes(&pipeline.spec.nodes);
        }
        uses.follow_texts();
        uses
    }

    /// The block keys of the tests to run: blocks and library functions.
    pub(crate) fn tests(&self) -> BTreeSet<String> {
        let functions = self.functions.iter().map(|f| format!("formula {f}"));
        // Only there when the library does not load, which breaks every formula.
        let library = std::iter::once("formula library".to_owned());
        self.blocks
            .iter()
            .cloned()
            .chain(functions)
            .chain(library)
            .collect()
    }

    fn nodes(&mut self, nodes: &[Node]) {
        for node in nodes {
            if node.kind == "block"
                && let Some(key) = node.config.get("block").and_then(Value::as_str)
            {
                self.block(key);
            }
            if let Some(at) = &node.authored_at {
                self.resource_suites.extend(resource_suites(at));
            }
            self.texts.extend(node.when.clone());
            self.config(&node.config);
        }
    }

    /// The config's text, and the scripts and files it names.
    fn config(&mut self, config: &serde_json::Map<String, Value>) {
        self.texts.push(Value::Object(config.clone()).to_string());
        let script = (config.get("scriptRef").and_then(Value::as_str))
            .and_then(|name| self.bundle.scripts.get(name))
            .map(|s| s.spec.file.clone());
        let named = crate::workbench::usage::strings(config)
            .into_iter()
            .map(str::to_owned);
        for path in named.chain(script).collect::<Vec<_>>() {
            let file = path.split('#').next().unwrap_or_default();
            if let Some(text) = self.bundle.file(file) {
                self.texts.push(text.to_owned());
            }
        }
    }

    fn block(&mut self, key: &str) {
        let Some(resource) = self.bundle.blocks.get(key) else {
            return;
        };
        if !self.blocks.insert(key.to_owned()) {
            return;
        }
        match &resource.spec.implementation {
            Implementation::Rhai { script_ref } => {
                let script =
                    serde_json::Map::from_iter([("scriptRef".into(), script_ref.clone().into())]);
                self.config(&script);
            }
            Implementation::Preset { block, settings } => {
                self.config(settings);
                self.block(block);
            }
            Implementation::Composite { nodes, output } => {
                self.texts.push(output.to_string());
                self.nodes(nodes);
            }
            Implementation::Wasm { .. } => {}
        }
    }

    /// Blocks named in any text (`run_block`, a function's block) and
    /// library functions called in one, until nothing new turns up.
    fn follow_texts(&mut self) {
        let library = crate::formulas::library_bodies(self.bundle);
        let keys: Vec<String> = self.bundle.blocks.keys().cloned().collect();
        let mut seen = 0;
        while seen < self.texts.len() {
            let fresh: Vec<String> = self.texts[seen..].to_vec();
            seen = self.texts.len();
            for text in &fresh {
                for key in keys.iter().filter(|k| text.contains(k.as_str())) {
                    self.block(key);
                }
                for (name, body) in &library {
                    if !self.functions.contains(name) && calls(text, name) {
                        self.functions.insert(name.clone());
                        self.texts.push(body.clone());
                    }
                }
            }
        }
    }
}

/// `NAME(` not preceded by a letter, digit or `_`.
fn calls(text: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].trim_start_matches([' ', '\t']);
        !before.is_some_and(ident) && after.starts_with('(')
    })
}

/// The suites of the resources on the path of `authoredAt`
/// (`<place> <stream>/<label>@<version>/…`): `resource-<label>-<version>`.
fn resource_suites(authored_at: &str) -> impl Iterator<Item = String> + '_ {
    let path = authored_at.split_once(' ').map_or("", |(_, path)| path);
    (path.split('/').skip(1))
        .filter_map(|key| key.split_once('@'))
        .map(|(label, version)| format!("resource-{label}-{}", version.replace('.', "-")))
}

#[cfg(test)]
mod tests {
    use super::{calls, resource_suites};

    #[test]
    fn a_call_is_a_name_before_a_parenthesis() {
        assert!(calls("HALF(3) + 1", "HALF"));
        assert!(calls("x * HALF (2)", "HALF"));
        assert!(!calls("UNHALF(3)", "HALF"));
        assert!(!calls("HALF + 1", "HALF"));
    }

    #[test]
    fn resources_come_from_the_authored_path() {
        let at = "library/p.yaml:4:9 authorize/features@1/inner@1.2";
        let suites: Vec<String> = resource_suites(at).collect();
        assert_eq!(suites, ["resource-features-1", "resource-inner-1-2"]);
    }
}
