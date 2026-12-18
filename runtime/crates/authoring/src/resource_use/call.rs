//! The call `resource: {use, prefix, bind, name}`: the resource it uses
//! and how (`super::Use`).

use std::collections::BTreeMap;

use decyra_model::Code;
use decyra_model::steps::is_value_name;
use serde_json::{Map, Value};

use super::Use;
use crate::fields::{At, Problems, known_keys};

/// The resource reference and its `Use` of `resource: {use, prefix, bind}`.
pub(crate) fn parse(call: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<(String, Use)> {
    known_keys(call, &["use", "prefix", "bind", "name"], at, p);
    let Some(reference) = call.get("use").and_then(Value::as_str) else {
        let message = "resource: expected `use: label` beside `prefix` and `bind`";
        p.push(at.problem(Code::Authoring, message));
        return None;
    };
    let mut found = Use::default();
    if let Some(prefix) = call.get("prefix") {
        let valid = prefix.as_str().filter(|x| is_value_name(&format!("{x}x")));
        let Some(prefix) = valid else {
            let message = "prefix: expected the start of a step name (a-z, then a-z, 0-9, _)";
            p.push(at.key("prefix").problem(Code::Authoring, message));
            return None;
        };
        found.prefix = Some(prefix.to_owned());
    }
    found.name = result_name(call, at, p).ok()?;
    if let Some(bind) = call.get("bind") {
        let names = bind
            .as_object()
            .map(|b| (b.iter()).filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))));
        let pairs: BTreeMap<String, String> = names.into_iter().flatten().collect();
        let all = bind.as_object().is_some_and(|b| b.len() == pairs.len());
        if !all
            || !pairs
                .iter()
                .all(|(k, v)| is_value_name(k) && is_value_name(v))
        {
            let message = "bind: expected step names, `{read: instead}`";
            p.push(at.key("bind").problem(Code::Authoring, message));
            return None;
        }
        found.bind = pairs;
    }
    Some((reference.to_owned(), found))
}

/// The `name` of a use's result, if any; `Err` (with a problem) when it
/// is no step name.
fn result_name(call: &Map<String, Value>, at: &At, p: &mut Problems) -> Result<Option<String>, ()> {
    let Some(name) = call.get("name") else {
        return Ok(None);
    };
    let Some(name) = name.as_str().filter(|n| is_value_name(n)) else {
        let message = "name: expected a step name (a-z, then a-z, 0-9, _)";
        p.push(at.key("name").problem(Code::Authoring, message));
        return Err(());
    };
    Ok(Some(name.to_owned()))
}
