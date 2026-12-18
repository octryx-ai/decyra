//! Profiles a step reads and writes, resolved to schema and profile type.
//! A step names its profiles with `schemaRef` (and `datasourceRef`):
//! `profile_read` reads, `profile_update` updates (merge) or writes
//! (`mode: replace`), `profile_pending_add` writes held contributions,
//! `profile_pending_take` takes them; of any other block one whose name
//! ends in `_read` reads, the others write. The type comes from `profile:`
//! in its `keys`/`changes` as text or setting, or from the step that
//! produces them (a script that writes `profile: "card"`); a type chosen at
//! run time is reported with its candidates: the texts and table fields
//! that flow into it, the types held for a take. A call of a block of the
//! solution counts with the profile steps inside it.

use serde_json::{Value, json};

use crate::producers::{Known, Scope};
use crate::profile_choice::{Choice, choices};

/// One profile a step touches.
#[derive(Clone)]
pub(crate) struct Touch {
    pub schema: Option<String>,
    pub store: String,
    pub profile: Option<String>,
    pub mode: &'static str,
    pub reason: Option<String>,
    /// For a type chosen at run time: the types the producer names.
    pub candidates: Vec<String>,
    /// The candidates are all it can be (a setting's list, the texts and
    /// tables that flow into it), not only the types the producer names.
    pub exhaustive: bool,
    /// Where the candidates come from besides texts (`table tables.kinds`).
    pub source: Vec<String>,
    /// The candidates are a guess: the producer could not be followed.
    pub low: bool,
}

impl Touch {
    pub fn json(&self) -> Value {
        let mut out = json!({"schema": self.schema, "store": self.store, "profile": self.profile, "mode": self.mode});
        if let Some(reason) = &self.reason {
            out["reason"] = json!(reason);
        }
        if !self.candidates.is_empty() {
            out["candidates"] = json!(self.candidates);
            out["exhaustive"] = json!(self.exhaustive);
        }
        if !self.source.is_empty() {
            out["source"] = json!(self.source.join(", "));
        }
        if self.low {
            out["confidence"] = json!("low");
        }
        out
    }
}

/// The profile steps inside each block of the solution, by block name.
pub(crate) type Blocks = std::collections::BTreeMap<String, Vec<Touch>>;

/// What the call of `block` with `body` touches, also through a block of
/// the solution.
pub(crate) fn of_step(block: &str, body: &Value, known: &Known, scope: &Scope) -> Vec<Touch> {
    // `- block: {block: <name>@<version>, …}` calls a block of the solution too.
    let called = (block == "block").then(|| body.get("block").and_then(Value::as_str));
    let base = (called.flatten().unwrap_or(block).split('@').next()).unwrap_or_default();
    let mut touches = Vec::new();
    touch(base, body, known, scope, &mut touches);
    for inner in crate::profile_blocks::of(known, base) {
        let mut inner = inner.clone();
        let through = format!("through block {base}");
        inner.reason = Some(
            inner
                .reason
                .map_or(through.clone(), |r| format!("{through}: {r}")),
        );
        touches.push(inner);
    }
    touches
}

/// How block `base` touches a profile, and why (when it is not plain).
fn mode(base: &str, body: &Value) -> Option<(&'static str, Option<&'static str>)> {
    let replace = body.get("mode").and_then(Value::as_str) == Some("replace");
    Some(match base {
        "profile_read" if body.get("overlay").is_some() => {
            ("read", Some("with held contributions (overlay)"))
        }
        "profile_update" if replace => ("write", None),
        "profile_update" => ("update", None),
        "profile_pending_add" => (
            "write",
            Some("held for a later write (profile_pending_add)"),
        ),
        "profile_pending_take" => (
            "take",
            Some("takes held contributions (profile_pending_take)"),
        ),
        _ if body.get("schemaRef").is_none() => return None,
        _ if base.ends_with("_read") => ("read", None),
        _ => ("write", None),
    })
}

/// The profile step `body` of block `base`: one touch per profile type it
/// resolves to, one per choice at run time, else one without a type.
pub(crate) fn touch(base: &str, body: &Value, known: &Known, scope: &Scope, out: &mut Vec<Touch>) {
    let Some((mode, why)) = mode(base, body) else {
        return;
    };
    let schema = body
        .get("schemaRef")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let store = body
        .get("datasourceRef")
        .and_then(Value::as_str)
        .unwrap_or_default();
    for choice in choices(body, schema.as_deref(), known, scope) {
        let (profile, reason, run) = match choice {
            Choice::Type(name, at) => (Some(name), at, None),
            Choice::Runtime(run) => (None, Some(run.reason.clone()), Some(run)),
            Choice::Unnamed => (None, None, None),
        };
        let run = run.unwrap_or_default();
        let reason = match (why, reason) {
            (Some(why), Some(r)) => Some(format!("{why}; {r}")),
            (why, r) => r.or(why.map(str::to_owned)),
        };
        let (schema, store) = (schema.clone(), store.to_owned());
        let exhaustive = profile.is_some() || run.exhaustive;
        out.push(Touch {
            schema,
            store,
            profile,
            mode,
            reason,
            exhaustive,
            candidates: run.candidates,
            source: run.source,
            low: run.low,
        });
    }
}
