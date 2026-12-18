//! The profile types held in a store by `profile_pending_add` steps: what a
//! `profile_pending_take` of the same store may take.

use std::rc::Rc;

use serde_json::Value;

use crate::producers::{Known, Scope};

/// The types held in one store.
pub(crate) struct Held {
    /// The types the holding steps write or may write.
    pub types: Vec<String>,
    /// Every holding step knows all it may hold.
    pub exhaustive: bool,
    /// The holding steps as `stream/step`.
    pub by: Vec<String>,
}

/// The types held in `store`; `None` while they are being found (a take
/// inside a holding step).
pub(crate) fn of(known: &Known, store: &str) -> Option<Rc<Held>> {
    if known.busy.get() {
        return None;
    }
    if let Some(found) = known.held.borrow().get(store) {
        return Some(Rc::clone(found));
    }
    known.busy.set(true);
    let held = Rc::new(compute(known, store));
    known.busy.set(false);
    (known.held.borrow_mut()).insert(store.to_owned(), Rc::clone(&held));
    Some(held)
}

fn compute(known: &Known, store: &str) -> Held {
    let mut held = Held {
        types: Vec::new(),
        exhaustive: true,
        by: Vec::new(),
    };
    for stream in &known.parsed.streams {
        let mut scope = Scope::new();
        known.of_procs(&stream.procs, &mut scope, &mut Vec::new());
        known.of_procs(&stream.after, &mut scope, &mut Vec::new());
        let mut add = |_: &[String], block: &str, body: &Value| {
            let base = block.split('@').next().unwrap_or_default();
            let here = body.get("datasourceRef").and_then(Value::as_str) == Some(store);
            if base != "profile_pending_add" || !here {
                return;
            }
            let step = body.get("name").and_then(Value::as_str).unwrap_or(base);
            held.by.push(format!("{}/{step}", stream.name));
            let mut touches = Vec::new();
            crate::profiles::touch(base, body, known, &scope, &mut touches);
            for touch in touches {
                let sure =
                    touch.profile.is_some() || (touch.exhaustive && !touch.candidates.is_empty());
                held.exhaustive &= sure;
                for name in touch.profile.iter().chain(&touch.candidates) {
                    if !held.types.contains(name) {
                        held.types.push(name.clone());
                    }
                }
            }
        };
        for list in [&stream.procs, &stream.after] {
            crate::profile_blocks::walk(known, list, &mut Vec::new(), &mut add);
        }
    }
    held.exhaustive &= !held.by.is_empty();
    held
}
