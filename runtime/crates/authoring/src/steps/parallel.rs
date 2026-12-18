//! `parallel: [[steps…], [steps…]]`: lanes that run at the same time (an
//! old-form `branch`), each from the current version of the stream; the
//! step after waits for all. Their changes come together in lane order:
//! one lane that changes the stream gives the next version; with more, the
//! fields a lane writes in a way known here (map operations, `into:
//! <field>`) are laid over the lane that changes it otherwise (a resource,
//! a formula set, `into: stream` — at most one such lane). Two lanes
//! writing the same field is a load error.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use super::{Lower, Lowered, Place};

/// What a lane writes to the stream.
#[derive(Default)]
struct Writes {
    set: BTreeSet<String>,
    removed: BTreeSet<String>,
    /// A step that changes fields not known here.
    unknown: Option<String>,
}

/// A lane that changes the stream: its number, its last version, its writes.
type Changed = (usize, String, Writes);

impl Lower {
    pub(super) fn parallel(
        &mut self,
        value: &Value,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let lanes = (value.as_array().filter(|l| !l.is_empty()))
            .ok_or("`parallel` is a list of lanes (each a list of steps or one step)")?;
        let before = self.cur.clone();
        let outer = std::mem::take(&mut self.out);
        let (mut lowered, mut changed) = (Vec::new(), Vec::new());
        for (i, lane) in lanes.iter().enumerate() {
            let mut here = path.to_vec();
            here.extend([Place::Key("parallel".into()), Place::Index(i)]);
            self.cur.clone_from(&before);
            let steps = match lane {
                Value::Array(steps) => {
                    self.list(steps, &here, when)?;
                    steps.clone()
                }
                step => {
                    self.step(step, &here, when)?;
                    vec![step.clone()]
                }
            };
            if self.cur != before {
                let mut writes = Writes::default();
                for s in &steps {
                    writes.add(s);
                }
                changed.push((i + 1, self.cur.clone(), writes));
            }
            lowered.push(std::mem::take(&mut self.out));
        }
        self.out = outer;
        let proc = json!({"branch": []});
        let (path, lanes) = (path.to_vec(), lowered);
        self.out.push(Lowered {
            proc,
            path: path.clone(),
            lanes,
        });
        self.cur = before;
        self.merge_lanes(&changed, &path, when)
    }

    /// The next version from the lanes that changed the stream.
    fn merge_lanes(
        &mut self,
        changed: &[Changed],
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        conflicts(changed)?;
        let base = changed
            .iter()
            .find(|c| c.2.unknown.is_some())
            .or(changed.first());
        let Some((_, base, _)) = base else {
            return Ok(());
        };
        if changed.len() == 1 {
            base.clone_into(&mut self.cur);
            return Ok(());
        }
        let (mut set, mut drop) = (Map::new(), Vec::new());
        for (_, end, writes) in changed.iter().filter(|c| &c.1 != base) {
            for field in &writes.set {
                set.insert(field.clone(), json!(format!("${{{end}.{field}}}")));
            }
            drop.extend(writes.removed.iter().map(|f| json!(f)));
        }
        let name = self.name();
        let mut body = json!({"name": name, "from": base, "set": set});
        if !drop.is_empty() {
            body["drop"] = json!(drop);
        }
        if let Some(w) = when {
            body["if"] = json!(w);
        }
        self.push(json!({ "map": body }), path);
        self.cur = name;
        Ok(())
    }
}

/// Two lanes writing the same field, or both changing fields not known here.
fn conflicts(changed: &[Changed]) -> Result<(), String> {
    for (a, (la, _, wa)) in changed.iter().enumerate() {
        for (lb, _, wb) in &changed[a + 1..] {
            let (fa, fb) = (wa.set.union(&wa.removed), wb.set.union(&wb.removed));
            let fb: BTreeSet<&String> = fb.collect();
            if let Some(field) = fa.into_iter().find(|f| fb.contains(f)) {
                return Err(format!(
                    "parallel: lanes {la} and {lb} both write the stream field '{field}'"
                ));
            }
            if let (Some(sa), Some(sb)) = (&wa.unknown, &wb.unknown) {
                return Err(format!(
                    "parallel: lanes {la} and {lb} both change stream fields not known here (lane {la}: {sa}, lane {lb}: {sb}); let one lane do so, the others with map steps or `into: <field>`"
                ));
            }
        }
    }
    Ok(())
}

impl Writes {
    /// The writes of one step (and of the steps it holds).
    fn add(&mut self, step: &Value) {
        let Some(map) = step.as_object() else { return };
        let nested = |key: &str| {
            map.get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        if map.contains_key("then") || map.contains_key("cases") {
            let cases = map
                .get("cases")
                .and_then(Value::as_object)
                .into_iter()
                .flatten();
            let lists = cases.filter_map(|(_, v)| v.as_array().cloned());
            for s in lists.chain([nested("then"), nested("else")]).flatten() {
                self.add(&s);
            }
            return;
        }
        if let Some(lock) = map.get("lock").and_then(Value::as_object) {
            let steps = lock
                .get("steps")
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            steps.for_each(|s| self.add(s));
            return;
        }
        for (key, value) in map {
            self.key(key, value);
        }
    }

    fn key(&mut self, key: &str, value: &Value) {
        let keys = || value.as_object().into_iter().flat_map(Map::keys).cloned();
        let texts = |v: &Value| v.as_str().map(str::to_owned);
        match key {
            "set" | "default" => self.set.extend(keys()),
            "copy" => self.set.extend(
                value
                    .as_object()
                    .into_iter()
                    .flat_map(Map::values)
                    .filter_map(texts),
            ),
            "rename" => {
                self.removed.extend(keys());
                self.set.extend(
                    value
                        .as_object()
                        .into_iter()
                        .flat_map(Map::values)
                        .filter_map(texts),
                );
            }
            "drop" => self
                .removed
                .extend(value.as_array().into_iter().flatten().filter_map(texts)),
            "into" if value != "stream" => self.set.extend(texts(value)),
            "into" | "keep" | "dropEmpty" | "renameAll" | "resource" | "calc" | "calc_set"
            | "formula" | "record" | "merge" => {
                let what = if key == "into" {
                    "into: stream".to_owned()
                } else {
                    format!("`{key}`")
                };
                self.unknown.get_or_insert(what);
            }
            _ => {}
        }
    }
}
