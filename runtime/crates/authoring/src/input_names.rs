//! An input's `names` and `set` (http, queue and feed): the event's keys
//! renamed before the contract reads them, and constants added. They go to
//! the entrypoint as `names` (with `keepJson`) and `set`; the model checks
//! what they may hold.

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::fields::{At, Problems, known_keys, map};

pub(crate) fn apply(
    input: &Map<String, Value>,
    trigger: &str,
    spec: &mut Map<String, Value>,
    at: &At,
    p: &mut Problems,
) {
    for key in ["names", "set"] {
        if input.contains_key(key) && !matches!(trigger, "http" | "queue" | "feed") {
            let message = format!("{key}: only on an `http`, `queue` or `feed` input");
            p.push(at.key(key).problem(Code::Authoring, message));
        }
    }
    if let Some(value) = input.get("names") {
        let at = at.key("names");
        if let Some(names) = map(value, &at, p) {
            known_keys(names, &crate::reference::NAMES.names(), &at, p);
            let mut out = names.clone();
            if let Some(kept) = out.remove("keep_json") {
                out.insert("keepJson".into(), kept);
            }
            if let Some(nulls) = out.remove("drop_null") {
                out.insert("dropNull".into(), nulls);
            }
            spec.insert("names".into(), Value::Object(out));
        }
    }
    if let Some(value) = input.get("set")
        && map(value, &at.key("set"), p).is_some()
    {
        spec.insert("set".into(), value.clone());
    }
}
