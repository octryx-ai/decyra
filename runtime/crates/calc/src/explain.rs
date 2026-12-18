//! Opt-in analysis of ordered, named rules. Instrument a private copy before
//! named entries are lowered. No trace values enter ordinary compiled steps.
use crate::Calc;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct RuleChange {
    pub name: String,
    pub before: Value,
    pub after: Value,
}

impl Calc {
    /// Evaluate once, reporting the watched value across each matched top-level
    /// named rule's then branch. The guard runs once even if the rule changes it.
    pub fn explain(
        &mut self,
        step: &Value,
        files: &BTreeMap<String, String>,
        event: &Value,
        watch: &str,
    ) -> Result<(Value, Vec<RuleChange>), String> {
        if !watch.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            || !watch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err("explain needs one set variable".into());
        }
        // Check the original first: instrumentation must never legitimise a
        // reference that would otherwise be undefined.
        self.compile(step, files)?;
        let mut copy = step.clone();
        let mut prefix = "ruleTrace_".to_owned();
        let source = step.to_string();
        while source.contains(&prefix) || files.values().any(|s| s.contains(&prefix)) {
            prefix.push('_');
        }
        let labels = instrument(&mut copy, &prefix, watch)?;
        let mut result = self.evaluate(&copy, files, event)?;
        let map = result.as_object_mut().ok_or("expected set output")?;
        let mut trace = Vec::new();
        for (name, keys) in labels {
            let matched = map.remove(&keys[0]) == Some(Value::Bool(true));
            let before = map.remove(&keys[1]).unwrap_or_default();
            let after = map.remove(&keys[2]).unwrap_or_default();
            if matched {
                trace.push(RuleChange {
                    name,
                    before,
                    after,
                });
            }
        }
        Ok((result, trace))
    }
}

fn early_stop(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("stopIf") || map.values().any(early_stop),
        Value::Array(rows) => rows.iter().any(early_stop),
        _ => false,
    }
}

type Labels = Vec<(String, [String; 3])>;
fn instrument(copy: &mut Value, prefix: &str, watch: &str) -> Result<Labels, String> {
    let rows = copy
        .get_mut("set")
        .and_then(Value::as_array_mut)
        .ok_or("explain needs an ordered set")?;
    let mut labels = Vec::new();

    for row in rows {
        let Some(name) = row["name"].as_str().filter(|_| row.get("when").is_some()) else {
            continue;
        };
        let name = name.to_owned();
        let body = row["then"].as_array_mut().ok_or("expected then list")?;
        let [hit, before, after] =
            ["hit", "before", "after"].map(|suffix| format!("{prefix}{}_{suffix}", labels.len()));
        if body.iter().any(early_stop) {
            return Err("cannot trace stopIf inside a named rule".into());
        }
        body.insert(0, json!({(hit.clone()): true}));
        body.insert(1, json!({(before.clone()): watch}));
        body.push(json!({(after.clone()): watch}));
        labels.push((name, [hit, before, after]));
    }
    if labels.is_empty() {
        return Err("no top-level named rules".into());
    }
    if let Some(outputs) = copy.get_mut("outputs").and_then(Value::as_array_mut) {
        outputs.extend(labels.iter().flat_map(|(_, keys)| keys).map(|s| json!(s)));
    }
    Ok(labels)
}
