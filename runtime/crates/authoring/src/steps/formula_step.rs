//! `formula:` and `record:` steps (`steps.rs`): a set of the library, a set
//! written here or one formula giving a record, merged into the stream; a
//! named formula step stays beside the stream.

use serde_json::{Map, Value, json};

use super::{Lower, Place};

impl Lower {
    /// `formula: <set>` (a set of the library), `formula: [entries]` (a
    /// set written here) or `record: <expression>` (one formula giving a
    /// record): it reads the stream as `stream`, its record is merged.
    pub(super) fn formula(
        &mut self,
        key: &str,
        value: &Value,
        (path, blank, local): (&[Place], bool, Option<&Value>),
        when: Option<&str>,
    ) -> Result<(), String> {
        let written = match (key, value) {
            ("formula", Value::Object(own))
                if own.contains_key("set") && !own.contains_key("name") =>
            {
                with_settings(own)?
            }
            ("formula", Value::Object(own)) => {
                self.named_formula(own, path, when);
                return Ok(());
            }
            _ => Written {
                set: value.clone(),
                extra: Map::new(),
                blank: false,
                local: None,
            },
        };
        let blank = blank || written.blank;
        let local = written.local.clone().or_else(|| local.cloned());
        let stream = self.bindable(path);
        let name = self.name();
        let mut call = call(key, &written, &stream, local)?;
        call["name"] = json!(name);
        if blank && call.get("set").is_some() {
            // The set's record keeps a blank name, so the merge removes it.
            call["keepBlank"] = json!(true);
        }
        if let Some(w) = when {
            call["if"] = json!(w);
        }
        self.push(json!({"formula": call}), path);
        let mut body = Map::new();
        body.insert("merge".into(), json!([name]));
        if blank {
            body.insert("nullRemoves".into(), json!(true));
        }
        self.stream_map(&mut body, path, when);
        Ok(())
    }

    /// A named formula step beside the stream: its value stays its own.
    fn named_formula(&mut self, own: &Map<String, Value>, path: &[Place], when: Option<&str>) {
        let stream = self.bindable(path);
        let mut call = own.clone();
        let mut bind = (call.get("bind").and_then(Value::as_object).cloned()).unwrap_or_default();
        if !bind.contains_key("stream") {
            bind.insert("stream".into(), json!(stream));
            call.insert("bindOptional".into(), json!(["stream"]));
        }
        call.insert("bind".into(), Value::Object(bind));
        if let Some(w) = when {
            call.insert("if".into(), json!(w));
        }
        self.push(json!({ "formula": call }), path);
    }
}

/// What a formula step writes: the set (or text), its other settings,
/// `blank: remove` and `local`.
struct Written {
    set: Value,
    extra: Map<String, Value>,
    blank: bool,
    local: Option<Value>,
}

/// A set written here with its settings (`formula: {set, blank, local, …}`).
fn with_settings(own: &Map<String, Value>) -> Result<Written, String> {
    let mut extra = own.clone();
    let blank = match extra.remove("blank") {
        None => false,
        Some(Value::String(b)) if b == "remove" => true,
        Some(_) => return Err("blank: `remove` (a blank result removes the field)".into()),
    };
    let local = extra.remove("local");
    let set = extra.remove("set").unwrap_or(Value::Null);
    Ok(Written {
        set,
        extra,
        blank,
        local,
    })
}

/// The settings of the `formula` block for a formula step: the set or the
/// record's formula, `local`, the other settings and the `stream` bind.
fn call(key: &str, w: &Written, stream: &str, local: Option<Value>) -> Result<Value, String> {
    let mut call = match (key, &w.set) {
        ("formula", Value::String(set)) => json!({"set": set}),
        ("formula", Value::Array(_)) => json!({"set": w.set}),
        ("record", Value::String(text)) => json!({"formula": text}),
        ("record", _) => return Err("record: one formula giving a record".into()),
        _ => return Err("formula: a set of the library by name, or a list of entries".into()),
    };
    if let Some(local) = local {
        call["local"] = local;
    }
    for (k, v) in &w.extra {
        call[k.as_str()] = v.clone();
    }
    if key == "formula" && w.set.is_string() {
        // A set of the library: its text is not seen here.
        call["bind"] = json!({ "stream": stream });
        call["bindOptional"] = json!(["stream"]);
    } else if super::reads_stream(&w.set) {
        call["bind"] = json!({ "stream": stream });
    }
    Ok(call)
}
