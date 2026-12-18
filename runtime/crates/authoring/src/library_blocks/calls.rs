//! The library blocks scripts and formulas call: every name a compiled
//! document, a copied script or document, or an already called library
//! block names literally (`BLOCK("x", …)`, `run_block("x", …)`,
//! `block("x")`, a formula set's `block: x` entry) becomes a block of the generated `kind: Script`
//! `decyra-library-blocks`, whose settings are the library's as written.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::Def;
use crate::compile::Parsed;
use crate::emit::{OUT_DIR, Writer};
use crate::out_stream::Scripts;

/// The generated script resource that holds the called library blocks.
const SCRIPT: &str = "decyra-library-blocks";

/// Writes the `kind: Script` with the library blocks the bundle calls by
/// name (with the scripts of its script blocks, and the scripts steps call
/// them with); none when nothing calls one.
pub(crate) fn write(parsed: &Parsed, copies: &[String], scripts: &Scripts, w: &mut Writer) {
    let defs = &parsed.library.defs;
    if defs.is_empty() {
        return;
    }
    super::rhai::runs(scripts, w);
    let chosen = chosen(defs, parsed, copies, w);
    let Some(first) = chosen.first() else {
        return;
    };
    let (file, script) = (
        format!("{OUT_DIR}/library-blocks.yaml"),
        format!("{OUT_DIR}/library-blocks.rhai"),
    );
    let catalogues: Vec<Option<Value>> = (chosen.iter())
        .map(|def| super::set_types::catalogues(parsed, def, w))
        .collect();
    let out = w.doc(&file, "Script", SCRIPT, &first.src);
    out.field(2, "file", &json!(script), Some(&first.src));
    out.line("  blocks:", Some(&first.src));
    for (def, catalogues) in chosen.iter().zip(catalogues) {
        let mut settings = super::rhai::settings(def);
        if let Some(paths) = catalogues {
            settings.insert("typeCatalogs".into(), paths);
        }
        let block = json!({ &def.block: settings });
        out.field(4, &def.name, &block, Some(&def.src));
    }
    super::rhai::units(&chosen, &file, w);
    w.text(&script, "()\n");
}

/// The library blocks a generated text, a copied file or a chosen block
/// calls by name.
fn chosen<'a>(defs: &'a [Def], parsed: &Parsed, copies: &[String], w: &Writer) -> Vec<&'a Def> {
    let mut called = BTreeSet::new();
    for text in w.texts() {
        names(text, &mut called);
    }
    for text in copied(parsed, copies) {
        names(&text, &mut called);
    }
    let mut chosen: Vec<&Def> = Vec::new();
    loop {
        let new: Vec<&Def> = (defs.iter())
            .filter(|d| called.contains(&d.name) && !chosen.iter().any(|c| c.name == d.name))
            .collect();
        if new.is_empty() {
            break;
        }
        for def in new {
            names(
                &Value::Object(def.settings.clone()).to_string(),
                &mut called,
            );
            chosen.push(def);
        }
    }
    chosen
}

/// The texts of the copied scripts and YAML documents.
fn copied(parsed: &Parsed, copies: &[String]) -> Vec<String> {
    copies.iter().filter_map(|f| text(parsed, f)).collect()
}

/// The text of a copied script or YAML document; `None` for other files
/// and for data files under `library/` (they hold models, not calls).
pub(super) fn text(parsed: &Parsed, file: &str) -> Option<String> {
    let data = parsed.tree.data.iter().any(|(rel, _)| rel == file);
    let rhai = std::path::Path::new(file)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rhai"));
    if data || !(rhai || crate::source::is_yaml(file)) {
        return None;
    }
    let at = (parsed.tree.origins.get(file)).map_or_else(|| parsed.root.join(file), Clone::clone);
    std::fs::read_to_string(at).ok()
}

/// The block names `text` calls literally, also inside JSON strings
/// (`BLOCK(\"x\", …)`); `BLOCK` in any case, as formulas write it.
pub(crate) fn names(text: &str, out: &mut BTreeSet<String>) {
    let lower = text.to_ascii_lowercase();
    for (at, call) in lower.match_indices("block(") {
        let before = text[..at].chars().next_back();
        let own_word = !before.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !own_word && !lower[..at].ends_with("run_") {
            continue;
        }
        let rest = text[at + call.len()..].trim_start();
        let rest = rest.strip_prefix('\\').unwrap_or(rest);
        let Some(rest) = rest.strip_prefix('"') else {
            continue;
        };
        let end = rest.find(['"', '\\']).unwrap_or(rest.len());
        out.insert(rest[..end].to_owned());
    }
    // A `block` entry of a formula set (`{"block":"x"}` as generated).
    for (at, key) in text.match_indices("\"block\":") {
        let rest = text[at + key.len()..].trim_start();
        if let Some(rest) = rest.strip_prefix('"') {
            let end = rest.find('"').unwrap_or(rest.len());
            out.insert(rest[..end].to_owned());
        }
    }
}
