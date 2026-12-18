//! Rhai functions over profile fields, for feature scripts. A missing value is
//! `()` (unit) and propagates like the reference implementation's `None`.
//! The heavy parts run natively; scripts only combine them.
//!
//! The block `profile_stats` of module `scoring` calls the same functions
//! (`window`, `since`, `age`, `distinct_count`, `rate`, `zscore`), so a
//! script step and the block give bit-identical values.

// Rhai passes registered arguments by value; borrowing is not an option.
#![allow(clippy::needless_pass_by_value)]

use decyra_sdk::ScriptPackage;
use rhai::{Array, Dynamic, Engine, FLOAT, INT, Map};
use serde_json::Value;

use crate::fields::Field;

mod complete;
mod values;

pub use values::number;
use values::{flag, km, list};

pub struct ProfileFunctions;

/// The unit of `age` without an argument: days.
pub const DAY: FLOAT = 86_400.0;
/// The scale of a `stats` field without an argument.
pub const DEFAULT_SCALE: INT = 1000;

impl ScriptPackage for ProfileFunctions {
    fn register(&self, engine: &mut Engine) {
        engine
            .register_fn("window", window)
            .register_fn("since", since)
            .register_fn("age", |first: Dynamic, t: Dynamic| age(&first, &t, DAY))
            .register_fn("age", |first: Dynamic, t: Dynamic, unit: Dynamic| {
                age(&first, &t, num(&unit).unwrap_or(DAY))
            })
            .register_fn("distinct_count", distinct_count)
            .register_fn("share", share)
            .register_fn("count_share", count_share)
            .register_fn("rate", rate)
            .register_fn("zscore", |x: Dynamic, stats: Dynamic| {
                zscore(&x, &stats, DEFAULT_SCALE)
            })
            .register_fn("zscore", |x: Dynamic, stats: Dynamic, scale: INT| {
                zscore(&x, &stats, scale)
            })
            .register_fn("number", number)
            .register_fn("flag", flag)
            .register_fn(
                "km",
                |from: Dynamic, to: Dynamic| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                    Ok(km(&list(&from)?, &list(&to)?))
                },
            )
            .register_fn(
                "csum",
                |values: Dynamic| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                    Ok(sum(list(&values)?.iter()))
                },
            )
            .register_fn("stats_view", stats_view)
            .register_fn("complete", complete::complete_now)
            .register_fn("complete", complete::complete);
        decyra_sdk::rows::register(engine);
    }
}

fn num(value: &Dynamic) -> Option<FLOAT> {
    value
        .as_float()
        .ok()
        .or_else(|| value.as_int().ok().map(|i| i as FLOAT))
}

/// A map, or a map table (node results and events are tables).
fn map(value: &Dynamic) -> Option<Map> {
    decyra_sdk::as_map(value)
}

/// Sum of the buckets that started within `span` seconds up to `t`; 0 without a field.
pub fn window(field: Dynamic, t: Dynamic, span: Dynamic) -> Dynamic {
    let (Some(buckets), Some(t), Some(span)) = (map(&field), num(&t), num(&span)) else {
        return Dynamic::from(0 as INT);
    };
    let mut inside = Vec::new();
    for (start, n) in &buckets {
        let Ok(start) = start.parse::<INT>() else {
            continue;
        };
        let start = start as FLOAT;
        if t - span < start && start <= t {
            inside.push(n.clone());
        }
    }
    sum(inside.iter())
}

pub fn since(last: Dynamic, t: Dynamic) -> Dynamic {
    match (num(&last), num(&t)) {
        (Some(last), Some(t)) => Dynamic::from((t - last).max(0.0)),
        _ => Dynamic::UNIT,
    }
}

pub fn age(first: &Dynamic, t: &Dynamic, unit: FLOAT) -> Dynamic {
    match (num(first), num(t)) {
        (Some(first), Some(t)) => Dynamic::from((t - first).max(0.0) / unit),
        _ => Dynamic::UNIT,
    }
}

/// A field value as JSON, for the field readers of the profile module.
fn json(value: &Dynamic) -> Option<Value> {
    decyra_sdk::scripts::json(value).ok()
}

pub fn distinct_count(field: Dynamic) -> Dynamic {
    let Some(value) = json(&field).filter(|v| v.as_object().is_some_and(|m| !m.is_empty())) else {
        return Dynamic::from(0 as INT);
    };
    let read = Field::Distinct { limit: 32 }
        .read(&value)
        .ok()
        .and_then(|v| v.as_i64());
    read.map_or(Dynamic::UNIT, Dynamic::from)
}

/// Python's `str()` of a JSON-like value, the key form of counted values.
pub fn key(value: &Dynamic) -> Option<String> {
    if value.is_unit() {
        return None;
    }
    if let Ok(b) = value.as_bool() {
        return Some(if b { "True" } else { "False" }.into());
    }
    if let Ok(f) = value.as_float() {
        return Some(crate::py::repr(&serde_json::json!(f)));
    }
    Some(value.to_string())
}

/// Python's `sum` (3.12+): integers stay integers; from the first float on,
/// Neumaier-compensated addition, the compensation added once at the end.
pub(crate) fn sum<'a>(values: impl Iterator<Item = &'a Dynamic>) -> Dynamic {
    let (mut int_total, mut float_mode) = (0 as INT, false);
    let (mut total, mut compensation) = (0.0 as FLOAT, 0.0 as FLOAT);
    for v in values {
        if !float_mode {
            if let Ok(i) = v.as_int() {
                int_total += i;
                continue;
            }
            float_mode = true;
            total = int_total as FLOAT;
        }
        let x = num(v).unwrap_or(0.0);
        let t = total + x;
        compensation += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    if !float_mode {
        return Dynamic::from(int_total);
    }
    if compensation != 0.0 && compensation.is_finite() {
        total += compensation;
    }
    Dynamic::from(total)
}

/// `sum(...)` as a float, for shares and rates.
fn total_of<'a>(values: impl Iterator<Item = &'a Dynamic>) -> FLOAT {
    num(&sum(values)).unwrap_or(0.0)
}

/// The share of `value` in a top-k field (`items` with counts, `others`).
pub fn share(topk: Dynamic, value: Dynamic) -> Dynamic {
    let (Some(topk), Some(value)) = (map(&topk), key(&value)) else {
        return Dynamic::UNIT;
    };
    let items = topk.get("items").and_then(map).unwrap_or_default();
    let first = |entry: &Dynamic| decyra_sdk::as_array(entry).and_then(|a| a.first().cloned());
    let counted: Vec<Dynamic> = items.values().filter_map(first).collect();
    let total = total_of(counted.iter()) + topk.get("others").and_then(num).unwrap_or(0.0);
    if total == 0.0 {
        return Dynamic::UNIT;
    }
    Dynamic::from(
        items
            .get(value.as_str())
            .and_then(first)
            .and_then(|n| num(&n))
            .map_or(0.0, |n| n / total),
    )
}

/// The share of `value` in a record of counts.
pub fn count_share(counts: Dynamic, value: Dynamic) -> Dynamic {
    let counts = map(&counts).unwrap_or_default();
    let total = total_of(counts.values());
    match key(&value) {
        Some(value) if total != 0.0 => {
            Dynamic::from(counts.get(value.as_str()).and_then(num).unwrap_or(0.0) / total)
        }
        _ => Dynamic::UNIT,
    }
}

pub fn rate(counts: Dynamic, names: Array) -> Dynamic {
    let counts = map(&counts).unwrap_or_default();
    let total = total_of(counts.values());
    if total == 0.0 {
        return Dynamic::UNIT;
    }
    let zero = Dynamic::from(0 as INT);
    let parts: Vec<Dynamic> = names
        .iter()
        .filter_map(key)
        .map(|n| counts.get(n.as_str()).unwrap_or(&zero).clone())
        .collect();
    let part = total_of(parts.iter());
    Dynamic::from(part / total)
}

/// (x - mean) / max(std, 0.1) of a stats field; `()` with fewer than 3 values.
pub fn zscore(x: &Dynamic, stats: &Dynamic, scale: INT) -> Dynamic {
    let (Some(x), Some(stats)) = (
        num(x),
        json(stats).filter(|s| s.as_array().is_some_and(|a| !a.is_empty())),
    ) else {
        return Dynamic::UNIT;
    };
    let read = Field::Stats { scale }.read(&stats).unwrap_or(Value::Null);
    match (
        read["count"].as_f64(),
        read["mean"].as_f64(),
        read["std"].as_f64(),
    ) {
        (Some(count), Some(mean), Some(std)) if count >= 3.0 => {
            Dynamic::from((x - mean) / std.max(0.1))
        }
        _ => Dynamic::UNIT,
    }
}

/// `{count, mean, std, max}` of a stats field (values divided by `scale`);
/// `()` for a missing or empty field.
fn stats_view(stats: Dynamic, scale: INT) -> Dynamic {
    let Some(value) = json(&stats).filter(|s| s.as_array().is_some_and(|a| !a.is_empty())) else {
        return Dynamic::UNIT;
    };
    let read = Field::Stats { scale }.read(&value).unwrap_or(Value::Null);
    rhai::serde::to_dynamic(&read).unwrap_or(Dynamic::UNIT)
}
