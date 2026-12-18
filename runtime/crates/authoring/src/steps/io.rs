//! An I/O step (`sql`, `http_call`, `profile_read` …) on the stream:
//! - `into: stream` merges its record into the stream in the same step,
//!   `into: <field>` sets the field to its value; a skipped or failed step
//!   merges nothing, or sets the field to null.
//! - `onError: {steps: […]}`: steps that run when the call fails (instead of
//!   `onError: skip` and checks of the missing value). Inside them `error`
//!   is `{message, status}` (`status` for an unexpected HTTP status), read
//!   from `failures.<step>`; it never goes into the stream by itself.

use decyra_model::steps::rewrite::{rename_expression, rename_template};
use serde_json::{Map, Value, json};

use super::forms::{add_if, both, rename_value};
use super::{Lower, Place};

/// Keys whose text is in the formula language (or a condition).
const EXPRESSIONS: [&str; 4] = ["if", "switch", "formula", "record"];

impl Lower {
    /// A block step as written (`stream` in its settings is the current
    /// version), with `into` and `onError: {steps}` taken off and lowered
    /// to the steps after it.
    pub(super) fn block(
        &mut self,
        key: &str,
        value: &Value,
        (path, skip_blank): (&[Place], bool),
        when: Option<&str>,
    ) -> Result<(), String> {
        let mut body = value.clone();
        let into = match body.as_object_mut().and_then(|m| m.remove("into")) {
            None => None,
            Some(Value::String(to)) if !to.is_empty() => Some(to),
            Some(_) => return Err("into: `stream` or the name of a field".into()),
        };
        let on_error = failure_steps(&mut body)?;
        rename_value(&mut body, &self.here());
        if let Some(w) = when {
            add_if(&mut body, w);
        }
        if into.is_none() && on_error.is_none() {
            self.push(json!({ key: body }), path);
            return Ok(());
        }
        let name = if let Some(own) = body.get("name").and_then(Value::as_str) {
            own.to_owned()
        } else {
            let name = self.name();
            body["name"] = json!(name);
            name
        };
        self.push(json!({ key: body }), path);
        if let Some(into) = into {
            // Under the branch's condition only: a step skipped by its own
            // `if` leaves `null`, which merges nothing.
            let mut map = Map::new();
            if into == "stream" {
                map.insert("merge".into(), json!([name]));
                if skip_blank {
                    map.insert("nullSkips".into(), json!(true));
                }
            } else {
                map.insert("set".into(), json!({ into: format!("${{{name}}}") }));
            }
            self.stream_map(&mut map, path, when);
        }
        if let Some(steps) = on_error {
            self.failed(&name, &steps, path, when)?;
        }
        Ok(())
    }

    /// The steps of `onError` under "the step failed": first its failure as
    /// the step `<name>__error`, which they read as `error`.
    fn failed(
        &mut self,
        name: &str,
        steps: &[Value],
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let guard = both(when, &format!("failures.{name} != ()"));
        let error = format!("{name}__error");
        let failure = |field: &str| format!("${{failures.{name}.{field}}}");
        let map = json!({"map": {
            "name": error, "from": "event", "keep": [], "if": guard,
            "set": {"message": failure("message"), "status": failure("status")},
        }});
        self.push(map, path);
        let mut steps = Value::Array(steps.to_vec());
        let rename = |n: &str| (n == "error").then(|| error.clone());
        error_named(&mut steps, &rename, false);
        let before = self.cur.clone();
        let mut here = path.to_vec();
        here.extend([Place::Key("onError".into()), Place::Key("steps".into())]);
        self.list(
            steps.as_array().map_or(&[][..], Vec::as_slice),
            &here,
            Some(&guard),
        )?;
        if self.cur != before {
            let end = self.cur.clone();
            self.join(&[end], &before, path, when);
        }
        Ok(())
    }
}

/// `onError: {steps: […]}` taken off a step (it then skips on failure).
fn failure_steps(body: &mut Value) -> Result<Option<Vec<Value>>, String> {
    let Some(map) = body.as_object_mut() else {
        return Ok(None);
    };
    let Some(Value::Object(on_error)) = map.get("onError") else {
        return Ok(None);
    };
    if !on_error.contains_key("steps") {
        return Ok(None);
    }
    let steps = match (on_error.len(), on_error.get("steps")) {
        (1, Some(Value::Array(steps))) => steps.clone(),
        _ => return Err("onError: `{steps: [ … ]}`, the steps when the call fails".into()),
    };
    map.insert("onError".into(), json!("skip"));
    Ok(Some(steps))
}

/// `error` in the steps' texts as the failure step: in formula texts and
/// conditions, and in `${…}` templates.
fn error_named(value: &mut Value, rename: &dyn Fn(&str) -> Option<String>, expression: bool) {
    match value {
        Value::String(text) if expression => *text = rename_expression(text, rename).0,
        Value::String(text) if text.contains("${") => *text = rename_template(text, rename).0,
        Value::Array(items) => {
            for item in items {
                error_named(item, rename, expression);
            }
        }
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                error_named(v, rename, expression || EXPRESSIONS.contains(&k.as_str()));
            }
        }
        _ => {}
    }
}
