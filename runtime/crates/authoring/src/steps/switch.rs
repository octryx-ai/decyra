//! `if` with `elif` and `switch` on the stream. `elif: [{<condition>:
//! [steps]}, …]` is the `if` in the `else` of the one before, so exactly
//! one branch runs, each condition on the stream before the `if`.
//!
//! `switch` on the stream: the value once (a formula on the stream before),
//! then the steps of the first case whose text equals it (`=` of the
//! formula language), else `else`; the stream goes on from the branch that
//! ran, as after `if`.
//!
//! ```yaml
//! - switch: stream.channel
//!   cases:
//!     "01": [resource: parse-app]
//!     "02": [resource: parse-browser]
//!   else: [set: {channel_known: "0"}]
//! ```

use serde_json::{Map, Value};

use super::forms::both;
use super::{Lower, Place};

impl Lower {
    pub(super) fn switch(
        &mut self,
        map: &Map<String, Value>,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let (value, cases) = parts(map)?;
        let test = self.condition(&case_formula(value, cases), path, when);
        let before = self.cur.clone();
        let mut ends = Vec::new();
        let branches = (cases.iter().enumerate())
            .map(|(i, (case, steps))| (Place::Key(case.clone()), i + 1, steps))
            .chain(
                map.get("else")
                    .map(|steps| (Place::Key("else".into()), 0, steps)),
            );
        for (place, n, steps) in branches {
            let steps = steps
                .as_array()
                .ok_or("switch: each case and `else` is a list of steps")?;
            let guard = both(when, &format!("{test} == \"{n}\""));
            self.cur.clone_from(&before);
            let mut here = path.to_vec();
            if n > 0 {
                here.push(Place::Key("cases".into()));
            }
            here.push(place);
            self.list(steps, &here, Some(&guard))?;
            if self.cur != before {
                ends.push(self.cur.clone());
            }
        }
        self.cur.clone_from(&before);
        self.join(&ends, &before, path, when);
        Ok(())
    }
}

/// The value and the cases of a `switch` step.
fn parts(map: &Map<String, Value>) -> Result<(&str, &Map<String, Value>), String> {
    let value = map
        .get("switch")
        .and_then(Value::as_str)
        .ok_or("switch: the value in the formula language (`switch: stream.channel`)")?;
    if let Some(k) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "switch" | "cases" | "else"))
    {
        return Err(format!("a `switch` step has `cases` and `else`, not '{k}'"));
    }
    let cases = map
        .get("cases")
        .and_then(Value::as_object)
        .ok_or("switch: `cases` maps each value to a list of steps")?;
    Ok((value, cases))
}

/// One formula: the number of the case that matches (as text), "0" for none.
fn case_formula(value: &str, cases: &Map<String, Value>) -> String {
    let mut args = vec![format!("({value})")];
    for (i, case) in cases.keys().enumerate() {
        args.push(format!("\"{}\"", case.replace('"', "\"\"")));
        args.push(format!("\"{}\"", i + 1));
    }
    args.push("\"0\"".into());
    format!("SWITCH({})", args.join(", "))
}

/// An `if` with `elif` as the same `if` with each `elif` in the `else`
/// of the one before; `None` without `elif`.
pub(super) fn elif_chain(map: &Map<String, Value>) -> Result<Option<Map<String, Value>>, String> {
    let Some(elif) = map.get("elif") else {
        return Ok(None);
    };
    let branches = elif
        .as_array()
        .ok_or("elif: a list of `{condition: [steps]}`")?;
    let mut otherwise = map.get("else").cloned();
    for branch in branches.iter().rev() {
        let one = branch.as_object().filter(|b| b.len() == 1);
        let Some((cond, steps)) = one.and_then(|b| b.iter().next()) else {
            return Err("elif: each entry is `{condition: [steps]}`".into());
        };
        let mut inner = Map::new();
        inner.insert("if".into(), Value::String(cond.clone()));
        inner.insert("then".into(), steps.clone());
        if let Some(rest) = otherwise {
            inner.insert("else".into(), rest);
        }
        otherwise = Some(Value::Array(vec![Value::Object(inner)]));
    }
    let mut outer = map.clone();
    outer.remove("elif");
    if let Some(rest) = otherwise {
        outer.insert("else".into(), rest);
    }
    Ok(Some(outer))
}
