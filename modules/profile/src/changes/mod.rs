//! `profile-changes`: what a profile schema of a draft changes against the
//! schema of the active release, per profile and field, with a severity:
//! `info` (e.g. a new field, `absent` in older profiles and `partial` from
//! their first event), `warn` (lossy or slow but correct, `deprecated`,
//! `drop` with a confirmation) and `error` (would mix or lose values
//! silently, or a field that goes away is still read). Nothing is changed.

mod fields;
mod params;
mod part;

use std::collections::BTreeSet;

use decyra_sdk::ChangeCheck;
use serde::Serialize;
use serde_json::{Value, json};

use crate::schema::Schema;
pub(crate) use part::Part;

pub struct ProfileChanges;

impl ChangeCheck for ProfileChanges {
    fn kind(&self) -> &'static str {
        "profile"
    }

    fn compare(
        &self,
        old: Option<&Value>,
        new: &Value,
        uses: &dyn Fn(&str) -> Vec<Value>,
    ) -> Result<Value, String> {
        let new = Schema::from_value(new)?;
        let old = old.filter(|o| !o.is_null()).map(renamed);
        let old = (old.as_ref().map(Schema::from_value))
            .transpose()
            .map_err(|e| format!("schema of the active release: {e}"))?;
        let empty = Schema::from_value(&json!({}))?;
        let changes = compare(old.as_ref().unwrap_or(&empty), &new, uses);
        let count = |severity: Severity| changes.iter().filter(|c| c.severity == severity).count();
        let summary = json!({
            "info": count(Severity::Info), "warn": count(Severity::Warn),
            "error": count(Severity::Error), "confirm": changes.iter().filter(|c| c.confirm).count(),
        });
        Ok(json!({"changes": changes, "summary": summary}))
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Severity {
    Info,
    Warn,
    Error,
}

/// One change; `field` is `None` for a whole profile type.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Finding {
    profile: String,
    field: Option<String>,
    change: &'static str,
    severity: Severity,
    /// The code and parameters of the first sentence of `message`.
    code: &'static str,
    params: serde_json::Map<String, Value>,
    message: String,
    /// Every sentence of `message` in order, each with its code, to
    /// translate it; `message` is their texts joined by a space.
    parts: Vec<Part>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint_code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    old: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    complete_after_seconds: Option<i64>,
    confirm: bool,
    used_by: Vec<Value>,
}

impl Finding {
    pub(crate) fn new(profile: &str, field: Option<&str>, change: &'static str) -> Self {
        Self {
            profile: profile.to_owned(),
            field: field.map(str::to_owned),
            change,
            severity: Severity::Info,
            code: "",
            params: serde_json::Map::new(),
            message: String::new(),
            parts: Vec::new(),
            hint: None,
            hint_code: None,
            from: None,
            old: None,
            new: None,
            complete_after_seconds: None,
            confirm: false,
            used_by: Vec::new(),
        }
    }

    pub(crate) fn says(
        mut self,
        severity: Severity,
        parts: impl IntoIterator<Item = Part>,
    ) -> Self {
        self.severity = self.severity.max(severity);
        self.parts = parts.into_iter().collect();
        self.told();
        self
    }

    /// Code, parameters and message from the parts.
    fn told(&mut self) {
        if let Some(first) = self.parts.first() {
            (self.code, self.params) = (first.code, first.params.clone());
        }
        let texts: Vec<&str> = self.parts.iter().map(|p| p.message.as_str()).collect();
        self.message = texts.join(" ");
    }

    /// The hint to use a new field name.
    pub(crate) fn new_name(&mut self) {
        (self.hint, self.hint_code) = (Some(NEW_NAME), Some("profile.hint.newName"));
    }

    /// Where the draft reads or writes `name`; a change that takes it away is an error then.
    pub(crate) fn read_by(mut self, used_by: Vec<Value>, takes_away: bool) -> Self {
        if takes_away && !used_by.is_empty() {
            self.severity = Severity::Error;
            self.parts.push(Part::new(
                "profile.usedBy.stillUsed",
                json!({}),
                "The draft still reads or writes it (see usedBy); what it writes there would be dropped without a word.",
            ));
            self.told();
        }
        self.used_by = used_by;
        self
    }
}

const NEW_NAME: &str = "Use a new field name and mark this one deprecated.";

/// The active release's schema under today's parameter names: a `links`
/// field's `amount` is `stats` (same stored value), so the rename alone is no
/// change.
fn renamed(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let links = map.get("type").and_then(Value::as_str) == Some("links");
            let entries = map.iter().map(|(k, v)| {
                let key = if links && k == "amount" && !map.contains_key("stats") {
                    "stats".to_owned()
                } else {
                    k.clone()
                };
                (key, renamed(v))
            });
            Value::Object(entries.collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(renamed).collect()),
        other => other.clone(),
    }
}

fn compare(old: &Schema, new: &Schema, uses: &dyn Fn(&str) -> Vec<Value>) -> Vec<Finding> {
    let names: BTreeSet<&String> = (old.profiles().chain(new.profiles()))
        .map(|(name, _)| name)
        .collect();
    let mut changes = Vec::new();
    for name in names {
        match (old.specs(name).ok(), new.specs(name).ok()) {
            (None, Some(_)) => changes.push(Finding::new(name, None, "added").says(
                Severity::Info,
                [Part::new(
                    "profile.type.added",
                    json!({"profile": name}),
                    "New profile type: its profiles start with their first event.",
                )],
            )),
            (Some(_), None) => changes.push(
                Finding::new(name, None, "removed")
                    .says(Severity::Warn, [Part::new(
                        "profile.type.removed",
                        json!({"profile": name}),
                        "Profile type removed: stored profiles stay, but are no longer read or written.",
                    )])
                    .read_by(uses(name), true),
            ),
            (Some(before), Some(after)) => {
                changes.extend(fields::compare(name, before, after, uses));
            }
            (None, None) => {}
        }
    }
    changes
}
