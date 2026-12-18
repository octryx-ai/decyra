//! A data file a step reads (a profile schema, a table, a rule set): YAML
//! when its path ends in `.yaml` or `.yml`, JSON otherwise. A YAML data file
//! passes the same strict gate as a resource file; the bundle ships the file
//! as written.

use std::path::Path;

use serde_json::Value;

use crate::diagnostic::Position;
use crate::gate::{self, MAX_NODES, SourceMap};

/// Whether `path` names a YAML file.
pub fn is_yaml(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

/// Whether a YAML file holds resources: a document with `apiVersion` or
/// `kind` at its top. Every other YAML file is data.
pub fn holds_resources(map: &SourceMap) -> bool {
    map.has_top_level("apiVersion") || map.has_top_level("kind")
}

/// The content of the data file `path`, by its extension; an error says
/// line and column where the text tells them (the caller names the file).
pub fn parse(path: &str, text: &str) -> Result<Value, String> {
    if !is_yaml(path) {
        return serde_json::from_str(text).map_err(|e| e.to_string());
    }
    if let Err(refusal) = gate::check(text) {
        return Err(match refusal.position {
            Some(p) => format!("{} at line {} column {}", refusal.message, p.line, p.column),
            None => refusal.message,
        });
    }
    // The gate bounds the nodes; the parser's own default (250,000) would
    // refuse a large table long before.
    let budget = serde_saphyr::budget! {
        max_nodes: MAX_NODES + 1,
        max_events: 3 * MAX_NODES,
    };
    // YAML 1.2 booleans only: `no`, `n`, `off` stay strings.
    let options = serde_saphyr::options! { strict_booleans: true, budget: budget };
    serde_saphyr::from_str_with_options(text, options).map_err(|e| e.to_string())
}

/// Where key path `at` (`card.fields.hist`) is written in the YAML data
/// file `text`, or its nearest written parent; `None` for JSON.
pub fn position(path: &str, text: &str, at: &str) -> Option<Position> {
    if !is_yaml(path) {
        return None;
    }
    gate::check(text).ok()?.position(0, at)
}
