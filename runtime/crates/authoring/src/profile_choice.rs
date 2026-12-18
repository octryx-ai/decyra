//! How a profile step chooses its profile types: written in its settings
//! (as text, a setting or a table field), or through the step that produces
//! its `keys`/`changes` — a script (what flows into its `profile:`), the
//! held contributions a take returns, a table.

use serde_json::json;

use crate::producers::{Known, Producer, Scope};

/// How a step chooses its profile type.
pub(crate) enum Choice {
    /// Known before it runs; with where it is named.
    Type(String, Option<String>),
    /// Chosen at run time.
    Runtime(Runtime),
    /// The step names no type at all.
    Unnamed,
}

/// A type chosen at run time.
#[derive(Default)]
pub(crate) struct Runtime {
    pub reason: String,
    pub candidates: Vec<String>,
    /// The candidates are all it can be.
    pub exhaustive: bool,
    /// Where the candidates come from besides texts.
    pub source: Vec<String>,
    /// The candidates are a guess.
    pub low: bool,
}

impl Runtime {
    fn plain(reason: String) -> Choice {
        Choice::Runtime(Self {
            reason,
            ..Self::default()
        })
    }
}

/// How a profile step chooses its types: by name in its settings, through
/// the steps its `keys`/`changes` read, else not at all.
pub(crate) fn choices(
    body: &serde_json::Value,
    schema: Option<&str>,
    known: &Known,
    scope: &Scope,
) -> Vec<Choice> {
    let types = schema.map_or_else(Default::default, |s| known.types(s));
    let mut choices = Vec::new();
    named(body, known, scope, &types, &mut choices);
    for key in ["keys", "changes"] {
        if let Some(serde_json::Value::String(expr)) = body.get(key) {
            produced(expr, known, scope, &types, &mut choices);
        }
    }
    if choices.is_empty() {
        choices.push(Choice::Unnamed);
    }
    choices
}

/// `profile:` written in the step's settings: as text, as `${setting:…}`,
/// as a table field (`${tables.kinds}`) or as another template.
fn named(
    value: &serde_json::Value,
    known: &Known,
    scope: &Scope,
    types: &[String],
    out: &mut Vec<Choice>,
) {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("profile") {
                let choice = match name
                    .strip_prefix("${setting:")
                    .and_then(|s| s.strip_suffix('}'))
                {
                    Some(setting) => setting_choice(setting, known),
                    None if name.contains("${") => templated(&bare(name), known, scope, types),
                    None => Choice::Type(name.clone(), None),
                };
                push(out, choice);
            }
            map.values()
                .for_each(|v| named(v, known, scope, types, out));
        }
        Value::Array(items) => items
            .iter()
            .for_each(|v| named(v, known, scope, types, out)),
        _ => {}
    }
}

/// A type written as an expression: a field of a `data` step gives the
/// types it holds, anything else is chosen at run time.
fn templated(expr: &str, known: &Known, scope: &Scope, types: &[String]) -> Choice {
    let path = expr.strip_prefix("nodes.").unwrap_or(expr);
    let reason = format!("chosen at run time from {expr}");
    let Some((step, field)) = path.split_once('.') else {
        return Runtime::plain(reason);
    };
    match crate::tables::types(known, scope, step, field, types) {
        Some(candidates) if !candidates.is_empty() => Choice::Runtime(Runtime {
            reason,
            candidates,
            exhaustive: true,
            source: vec![format!("table {step}.{field}")],
            low: false,
        }),
        _ => Runtime::plain(reason),
    }
}

/// A type set by an installation setting: its candidates when
/// `server.yaml` lists them (`settings: {kind: [card, device]}`).
fn setting_choice(setting: &str, known: &Known) -> Choice {
    let entry = (known.parsed.server.iter().flat_map(|s| &s.settings)).find(|n| n.name == setting);
    let candidates: Vec<String> = (entry.and_then(|n| n.value.as_array()).into_iter().flatten())
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    Choice::Runtime(Runtime {
        reason: format!("chosen at run time from setting {setting}"),
        exhaustive: !candidates.is_empty(),
        candidates,
        ..Runtime::default()
    })
}

/// `keys`/`changes` as an expression: what the steps it reads say.
fn produced(expr: &str, known: &Known, scope: &Scope, types: &[String], out: &mut Vec<Choice>) {
    let mut roots = std::collections::BTreeSet::new();
    crate::reads::of_value(&json!(expr), &mut roots);
    let from = bare(expr);
    let mut said = false;
    for root in &roots {
        let Some(producer) = scope.get(root) else {
            continue;
        };
        said = true;
        let choice = match producer {
            Producer::Script(file) => {
                crate::profile_script::choices(file, &from, known, scope, types, out);
                continue;
            }
            Producer::Take(store) => taken(store, &from, known, types),
            Producer::Data(_) => {
                let field = from.split_once('.').map_or("", |(_, f)| f);
                let found = crate::tables::types(known, scope, root, field, types);
                Choice::Runtime(Runtime {
                    reason: format!("chosen at run time from {from} (table {root})"),
                    source: vec![format!("table {root}")],
                    low: true,
                    candidates: found.unwrap_or_default(),
                    exhaustive: false,
                })
            }
            Producer::Other(block) => Runtime::plain(format!(
                "chosen at run time from {from} (step {root}, {block})"
            )),
        };
        push(out, choice);
    }
    if !said {
        out.push(Runtime::plain(format!("chosen at run time from {from}")));
    }
}

/// The held contributions a take of `store` returns: the types the steps
/// holding them in that store write.
fn taken(store: &str, from: &str, known: &Known, types: &[String]) -> Choice {
    let reason = format!("chosen at run time from {from} (held contributions taken)");
    let Some(held) = crate::held::of(known, store) else {
        return Runtime::plain(reason);
    };
    let candidates: Vec<String> = (types.iter())
        .filter(|t| held.types.contains(t))
        .cloned()
        .collect();
    let source =
        (!held.by.is_empty()).then(|| format!("held in {store} by {}", held.by.join(", ")));
    Choice::Runtime(Runtime {
        reason,
        exhaustive: held.exhaustive && !candidates.is_empty(),
        low: !held.exhaustive && !candidates.is_empty(),
        candidates,
        source: source.into_iter().collect(),
    })
}

/// Adds `choice` unless the same type or the same run-time choice is there.
pub(crate) fn push(out: &mut Vec<Choice>, choice: Choice) {
    let seen = out.iter().any(|c| match (c, &choice) {
        (Choice::Type(a, _), Choice::Type(b, _)) => a == b,
        (Choice::Runtime(a), Choice::Runtime(b)) => a.reason == b.reason,
        _ => false,
    });
    if !seen {
        out.push(choice);
    }
}

/// An expression without its `${…}`.
fn bare(expr: &str) -> String {
    let inner = expr
        .trim()
        .strip_prefix("${")
        .and_then(|e| e.strip_suffix('}'));
    inner.unwrap_or(expr).trim().to_owned()
}
