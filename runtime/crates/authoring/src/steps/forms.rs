//! The steps that call others or branch (`steps.rs`): `resource`/`calc`,
//! `calc_set`, `formula`, `if`/`then`/`else`; and the renaming of `stream`
//! in a block's settings.

use serde_json::{Map, Value, json};

use decyra_model::steps::rewrite::{rename_expression, rename_template};

use super::{Lower, Place};

impl Lower {
    /// The unit's inputs (`io`: unit name → stream name) as `in`, its set,
    /// its record merged into the stream.
    pub(super) fn calc_set(
        &mut self,
        value: &Value,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let set = value
            .get("set")
            .and_then(Value::as_str)
            .ok_or("calc_set: `set` names the unit's formula set")?;
        let io = value
            .get("io")
            .and_then(Value::as_object)
            .ok_or("calc_set: `io` maps unit names to stream names")?;
        let (ins, outs) = sides(io);
        let (ins, outs) = (&ins, outs.as_ref());
        let inputs = self.name();
        let mut map = json!({"name": inputs, "from": self.cur, "keep": names(ins, false), "rename": renames(ins, false)});
        if let Some(w) = when {
            map["if"] = json!(w);
        }
        self.push(json!({"map": map}), path);
        let unit = self.name();
        let mut call = json!({"set": set, "name": unit, "bind": {"in": inputs}});
        if let Some(w) = when {
            call["if"] = json!(w);
        }
        self.push(json!({"formula": call}), path);
        let result = match outs {
            None => unit,
            Some(outs) => {
                let picked = self.name();
                let mut map = json!({"name": picked, "from": unit, "keep": names(outs, true), "rename": renames(outs, true)});
                if let Some(w) = when {
                    map["if"] = json!(w);
                }
                self.push(json!({"map": map}), path);
                picked
            }
        };
        let mut body = Map::new();
        body.insert("merge".into(), json!([result]));
        self.stream_map(&mut body, path, when);
        Ok(())
    }
}

/// The two sides of `io`: `{inputs: {…}, outputs: {…}}` (outputs also as a
/// list of names, the same in the unit and the stream), or the inputs
/// alone (then every value of the set is merged).
fn sides(io: &Map<String, Value>) -> (Map<String, Value>, Option<Map<String, Value>>) {
    match (io.get("inputs"), io.get("outputs")) {
        (Some(Value::Object(i)), Some(Value::Array(names))) => {
            let same = (names.iter().filter_map(Value::as_str))
                .map(|n| (n.to_owned(), json!(n)))
                .collect();
            (i.clone(), Some(same))
        }
        (Some(Value::Object(i)), o) => (i.clone(), o.and_then(Value::as_object).cloned()),
        _ => (io.clone(), None),
    }
}

/// The names `io` picks: the stream names (inputs) or the unit names
/// (outputs).
fn names(io: &Map<String, Value>, unit_side: bool) -> Vec<Value> {
    if unit_side {
        io.keys().map(|k| json!(k)).collect()
    } else {
        io.values().cloned().collect()
    }
}

/// The renames between the two sides: stream → unit for inputs, unit →
/// stream for outputs; a name the same on both sides is no rename.
fn renames(io: &Map<String, Value>, to_stream: bool) -> Map<String, Value> {
    (io.iter())
        .filter_map(|(unit, stream)| {
            let stream = stream.as_str()?;
            let (from, to) = if to_stream {
                (unit.as_str(), stream)
            } else {
                (stream, unit.as_str())
            };
            (from != to).then(|| (from.to_owned(), json!(to)))
        })
        .collect()
}

impl Lower {
    /// Both branches under their condition (on the version before), then
    /// the version of the branch that ran.
    pub(super) fn branch(
        &mut self,
        map: &Map<String, Value>,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let chain = super::switch::elif_chain(map)?;
        let map = chain.as_ref().unwrap_or(map);
        let cond = map
            .get("if")
            .and_then(Value::as_str)
            .ok_or("`then` needs `if: condition`")?;
        if let Some(k) = map
            .keys()
            .find(|k| !matches!(k.as_str(), "if" | "then" | "else"))
        {
            return Err(format!("an `if` step has `then` and `else`, not '{k}'"));
        }
        let before = self.cur.clone();
        let test = self.condition(cond, path, when);
        let yes = both(when, &format!("{test} == true"));
        let no = both(when, &format!("{test} != true"));
        let mut ends = Vec::new();
        for (key, guard) in [("then", yes), ("else", no)] {
            let Some(list) = map.get(key) else { continue };
            let steps = list
                .as_array()
                .ok_or_else(|| format!("`{key}` is a list of steps"))?;
            self.cur.clone_from(&before);
            let mut here = path.to_vec();
            here.push(Place::Key(key.into()));
            self.list(steps, &here, Some(&guard))?;
            if self.cur != before {
                ends.push(self.cur.clone());
            }
        }
        self.cur.clone_from(&before);
        self.join(&ends, &before, path, when);
        Ok(())
    }

    /// After a branch: the version of the branch that ran (the others are
    /// `null`), else the one before.
    pub(super) fn join(
        &mut self,
        ends: &[String],
        before: &str,
        path: &[Place],
        when: Option<&str>,
    ) {
        if ends.is_empty() {
            return;
        }
        let name = self.name();
        let args: Vec<&str> = (ends.iter().map(String::as_str))
            .chain(std::iter::once(before))
            .collect();
        let formula = format!("COALESCE({})", args.join(", "));
        // Under the condition of the branch it closes: a nested join whose
        // branch did not run is null, not the stream before it.
        let mut call = json!({"name": name, "formula": formula});
        if let Some(w) = when {
            call["if"] = json!(w);
        }
        self.push(json!({ "formula": call }), path);
        self.cur = name;
    }

    /// The condition in the formula language, as in a formula set: one
    /// formula step on the stream before; the branches ask its value.
    pub(super) fn condition(&mut self, cond: &str, path: &[Place], when: Option<&str>) -> String {
        let test = self.name();
        let mut call = json!({"name": test, "formula": cond});
        if super::reads_stream(&json!(cond)) {
            call["bind"] = json!({ "stream": self.bindable(path) });
        }
        if let Some(w) = when {
            call["if"] = json!(w);
        }
        self.push(json!({"formula": call}), path);
        test
    }
}

pub(super) fn both(outer: Option<&str>, inner: &str) -> String {
    match outer {
        Some(o) => format!("({o}) && ({inner})"),
        None => inner.to_owned(),
    }
}

pub(super) fn add_if(body: &mut Value, when: &str) {
    if let Some(map) = body.as_object_mut() {
        let cond = match map.get("if").and_then(Value::as_str) {
            Some(own) => both(Some(when), own),
            None => when.to_owned(),
        };
        map.insert("if".into(), json!(cond));
    }
}

/// `stream` in the templates and conditions of a block's settings.
pub(super) fn rename_value(value: &mut Value, rename: &dyn Fn(&str) -> Option<String>) {
    match value {
        Value::String(text) if text.contains("${") => *text = rename_template(text, rename).0,
        Value::Array(items) => items.iter_mut().for_each(|v| rename_value(v, rename)),
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                match (k.as_str(), v) {
                    ("if", Value::String(text)) => *text = rename_expression(text, rename).0,
                    (_, v) => rename_value(v, rename),
                }
            }
        }
        _ => {}
    }
}
