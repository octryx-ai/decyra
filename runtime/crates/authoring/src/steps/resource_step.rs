//! `resource:` / `calc:` in `steps:`: a resource on the current stream (its
//! result is the stream named after it); a second use in one stream with
//! `as` (its steps `<as>_…`, result `<as>_<label>`); with `bind` a call on
//! other steps (a side stream): the resource reads the bound steps, its
//! result is readable as `<label>` (or `<as>_<label>`) and the stream stays.

use serde_json::{Map, Value, json};

use super::{Lower, Place, result_name};

impl Lower {
    pub(super) fn resource(
        &mut self,
        value: &Value,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let (label, as_name, bind) = parts(value)?;
        let mut call = json!({"use": label});
        if let Some(bind) = bind {
            // `stream` as a bound value: the stream at this step.
            let stream = self.bindable(path);
            let bound: Map<String, Value> = (bind.iter())
                .map(|(k, v)| match v.as_str() {
                    Some("stream") => (k.clone(), json!(stream)),
                    _ => (k.clone(), v.clone()),
                })
                .collect();
            call["bind"] = Value::Object(bound);
        } else {
            // The input (`event`) is no step a formula inside may bind.
            call["bind"] = json!({ "stream": self.bindable(path) });
        }
        // A second use: its own step names, as `prefix` gives in `processors:`.
        if let Some(as_name) = as_name {
            call["prefix"] = json!(format!("{as_name}_"));
        }
        let mut proc = json!({ "resource": call });
        if let Some(w) = when {
            proc["if"] = json!(w);
        }
        self.push(proc, path);
        if bind.is_none() {
            self.cur = match as_name {
                Some(as_name) => format!("{as_name}_{}", result_name(label)),
                None => result_name(label),
            };
        }
        Ok(())
    }
}

type Parts<'a> = (&'a str, Option<&'a str>, Option<&'a Map<String, Value>>);

/// `x`, or `{use: x, as: y, bind: {read: step}}`.
fn parts(value: &Value) -> Result<Parts<'_>, String> {
    match value {
        Value::String(label) => Ok((label, None, None)),
        Value::Object(call) => {
            if let Some(k) = call
                .keys()
                .find(|k| !matches!(k.as_str(), "use" | "as" | "bind"))
            {
                return Err(format!("resource: `use`, `as` and `bind`, not '{k}'"));
            }
            let label = (call.get("use").and_then(Value::as_str))
                .ok_or("resource: `{use: <label>, as: <name>, bind: {…}}`")?;
            let as_name = call.get("as").and_then(Value::as_str);
            let bind = match call.get("bind") {
                None => None,
                Some(Value::Object(bind)) => Some(bind),
                Some(_) => {
                    return Err("resource: `bind` maps what the resource reads to steps".into());
                }
            };
            if as_name.is_none() && bind.is_none() {
                return Err("resource: `{use: <label>, as: <name>}` or `{use, bind}`".into());
            }
            Ok((label, as_name, bind))
        }
        _ => Err("`resource`/`calc` names a resource: `calc: order_score`".into()),
    }
}
