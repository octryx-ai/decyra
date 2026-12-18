//! Warnings about contribution times in the wrong unit: a profile type with
//! `timeUnit: {perSecond: N}` written by a `profile_update` or
//! `profile_pending_add` step whose contribution `time` is visibly in
//! another unit. Only what is written: a number (0 or any constant),
//! `meta.now`, `NOW()` or `now_ms()` (epoch milliseconds, wrong unless N is
//! 1000), in the step's own `changes` or in a map literal of the script that
//! produces them (`crate::time_script`). Computed times, formula steps and
//! types without `timeUnit` are not judged.

use std::collections::BTreeSet;
use std::num::FpCategory;

use decyra_model::profile_schema::option;
use decyra_model::{Code, Diagnostic};
use serde_json::{Value, json};

use crate::procs::{Kind, Proc};
use crate::producers::{Known, Producer, Scope};
use crate::source::Src;

/// A contribution time whose unit shows in how it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Time {
    Zero,
    /// A number, as written.
    Constant(String),
    /// The run's clock in epoch milliseconds, as written.
    Clock(String),
}

/// A visible time of one profile type, and where it is written besides
/// the step (`" (script …)"` or empty).
pub(crate) type Found = (String, Time, String);

/// `profile-time-unit` for each step of the streams (all, or `selected`).
pub(crate) fn warnings(known: &Known, selected: Option<&BTreeSet<String>>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for stream in &known.parsed.streams {
        if selected.is_some_and(|s| !s.contains(&stream.name)) {
            continue;
        }
        let mut scope = Scope::new();
        known.of_procs(&stream.procs, &mut scope, &mut Vec::new());
        known.of_procs(&stream.after, &mut scope, &mut Vec::new());
        let mut walk = Walk {
            known,
            scope: &scope,
            out: &mut out,
            trail: Vec::new(),
        };
        walk.list(&stream.procs);
        walk.list(&stream.after);
    }
    out
}

struct Walk<'a, 'k> {
    known: &'a Known<'k>,
    scope: &'a Scope,
    out: &'a mut Vec<Diagnostic>,
    /// The resources being walked, so that none is entered twice.
    trail: Vec<String>,
}

impl Walk<'_, '_> {
    fn list(&mut self, procs: &[Proc]) {
        for proc in procs {
            match &proc.kind {
                Kind::Block { block, body, .. } => self.step(block, body, &proc.src),
                Kind::Resource { label, version } => {
                    let library = &self.known.parsed.library;
                    let Ok(found) = library.find(label, version.as_deref()) else {
                        continue;
                    };
                    if !self.trail.contains(&found.key()) {
                        self.trail.push(found.key());
                        self.list(&found.procs);
                        self.trail.pop();
                    }
                }
                Kind::Branch(lanes) => lanes.iter().for_each(|lane| self.list(lane)),
                Kind::If {
                    then, otherwise, ..
                } => {
                    self.list(then);
                    self.list(otherwise);
                }
                Kind::Switch(cases) => cases.iter().for_each(|c| self.list(&c.procs)),
                Kind::Script { .. } | Kind::FormulaSet { .. } => {}
            }
        }
    }

    fn step(&mut self, block: &str, body: &Value, src: &Src) {
        let base = block.split('@').next().unwrap_or_default();
        let schema = body.get("schemaRef").and_then(Value::as_str);
        let (true, Some(schema)) = (
            matches!(base, "profile_update" | "profile_pending_add"),
            schema,
        ) else {
            return;
        };
        let step = body.get("name").and_then(Value::as_str).unwrap_or(base);
        let mut found = Vec::new();
        match body.get("changes") {
            Some(Value::Array(items)) => found.extend(items.iter().filter_map(inline)),
            Some(Value::String(expr)) => self.produced(expr, &mut found),
            _ => {}
        }
        let content = self.known.schema(schema);
        for (profile, time, from) in found {
            let Some(n) = per_second(&content[profile.as_str()]) else {
                continue;
            };
            let Some(why) = mismatch(&time, n) else {
                continue;
            };
            let message = format!(
                "step '{step}': profile type '{profile}' counts contribution times in {} (timeUnit perSecond: {n}), but {why}{from}",
                unit(n)
            );
            let params =
                json!({"step": step, "profile": profile, "perSecond": n, "time": text(&time)});
            let warning = src
                .problem(Code::ProfileTimeUnit, message)
                .with_params(params);
            if !self.out.contains(&warning) {
                self.out.push(warning);
            }
        }
    }

    /// The times the scripts that produce `changes` write.
    fn produced(&self, expr: &str, found: &mut Vec<Found>) {
        let mut roots = BTreeSet::new();
        crate::reads::of_value(&json!(expr), &mut roots);
        for root in &roots {
            if let Some(Producer::Script(file)) = self.scope.get(root) {
                found.extend(crate::time_script::times(self.known, file));
            }
        }
    }
}

/// A contribution written in the step: `{profile: <type>, time: …}`.
fn inline(item: &Value) -> Option<Found> {
    let profile = item.get("profile").and_then(Value::as_str);
    let profile = profile.filter(|p| !p.contains("${"))?;
    let time = match item.get("time")? {
        Value::Number(n) => number(&n.to_string()),
        Value::String(written) => written_time(written.trim()),
        _ => None,
    }?;
    Some((profile.to_owned(), time, String::new()))
}

/// `${meta.now}`, `${NOW()}`, or a number written as text.
fn written_time(written: &str) -> Option<Time> {
    let Some(inner) = written.strip_prefix("${").and_then(|e| e.strip_suffix('}')) else {
        return number(written);
    };
    let inner: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
    matches!(inner.as_str(), "meta.now" | "NOW()" | "now_ms()").then_some(Time::Clock(inner))
}

/// A number as written: 0, else a constant.
pub(crate) fn number(written: &str) -> Option<Time> {
    let value: f64 = written.parse().ok()?;
    Some(if value.classify() == FpCategory::Zero {
        Time::Zero
    } else {
        Time::Constant(written.to_owned())
    })
}

/// `timeUnit: {perSecond: N}` of a profile type, when written.
fn per_second(profile: &Value) -> Option<i64> {
    let (_, unit) = option(profile.as_object()?, "timeUnit")?;
    let (_, n) = option(unit.as_object()?, "perSecond")?;
    n.as_i64().filter(|n| *n > 0)
}

/// Why `time` is not in a unit of `n` per second; `None` when it may be.
fn mismatch(time: &Time, n: i64) -> Option<String> {
    Some(match time {
        Time::Zero => {
            "the contribution time is 0: expire and age limits compare with 0 and misfire"
                .to_owned()
        }
        Time::Constant(c) => {
            format!("the contribution time is the constant {c}, not the time of the event")
        }
        Time::Clock(c) if n != 1000 => format!(
            "the contribution time is {c}, in epoch milliseconds; convert it to the type's unit"
        ),
        Time::Clock(_) => return None,
    })
}

fn unit(n: i64) -> String {
    match n {
        1 => "epoch seconds".to_owned(),
        1000 => "epoch milliseconds".to_owned(),
        n => format!("epoch seconds × {n}"),
    }
}

fn text(time: &Time) -> &str {
    match time {
        Time::Zero => "0",
        Time::Constant(c) | Time::Clock(c) => c,
    }
}
