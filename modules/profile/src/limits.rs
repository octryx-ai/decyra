//! Lifetimes and age limits of a profile schema. Durations are written as
//! `90d`, `12h`, `30m`, `45s`, `1y` (365 days) or a number of seconds and
//! counted in the type's time unit: `timeUnit: {perSecond: 100000}` says
//! that a contribution time of 100000 is one second (default 1, epoch
//! seconds). Option keys may differ in case, spaces, `_` and `-`.
//! See docs/concepts/profiles.md.

use decyra_sdk::profile_schema::{TYPE_OPTIONS, canonical};
use serde_json::{Map, Value};

/// `expire` and `timeUnit` of a profile type.
#[derive(Debug, Clone, Copy)]
pub struct TypeOptions {
    /// The document's lifetime in seconds, for `ttlSeconds` left out.
    pub expire: Option<u64>,
    /// Contribution times per second.
    pub per_second: i64,
}

impl TypeOptions {
    /// From a documented type (`None`: the short form, which has none).
    pub fn parse(map: Option<&Map<String, Value>>) -> Result<Self, String> {
        let wanted = TYPE_OPTIONS.map(canonical);
        let mut options: Map<String, Value> = (map.into_iter().flatten())
            .filter(|(key, _)| wanted.contains(&canonical(key)))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let expire = take(&mut options, "expire")?
            .map(|v| seconds(&v))
            .transpose()?;
        let per_second = match take(&mut options, "timeUnit")? {
            None => 1,
            Some(Value::Object(mut unit)) => {
                let per = take(&mut unit, "perSecond")?;
                match (per.as_ref().and_then(Value::as_i64), unit.keys().next()) {
                    (Some(n), None) if n > 0 => n,
                    _ => return Err("timeUnit must be {perSecond: <whole number above 0>}".into()),
                }
            }
            Some(other) => return Err(format!("timeUnit must be {{perSecond: n}}, got {other}")),
        };
        Ok(Self {
            expire: expire.map(i64::cast_unsigned),
            per_second,
        })
    }
}

/// `{group key: entries}` capped per group, newest kept (`outcomesByKey`).
#[derive(Debug, Clone)]
pub struct PerGroup {
    /// The key parts that form the group, by index after `separator`.
    pub parts: Vec<usize>,
    pub separator: String,
    pub n: usize,
}

/// A field's lifetime and age limits, in its type's time unit.
#[derive(Debug, Clone, Default)]
pub struct Limits {
    /// Not written for this long: absent on read, dropped at the next write.
    pub expire: Option<i64>,
    /// `recent` and `bucketsByKey`: older than this before the newest goes.
    pub max_age: Option<i64>,
    /// `bucketsByKey`: `(rows, max age)`, the tighter age above that many rows.
    pub crowded: Option<(usize, i64)>,
    pub per_group: Option<PerGroup>,
}

impl Limits {
    /// Takes the options out of field spec `map`, checked against its type.
    pub fn take(map: &mut Map<String, Value>, per_second: i64) -> Result<Self, String> {
        let kind = map
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let age = |v: Value| in_unit(&v, per_second);
        if kind == "outcomesByKey" {
            outcomes_max_age(map, per_second)?;
        }
        let limits = Self {
            expire: take(map, "expire")?.map(age).transpose()?,
            max_age: take(map, "maxAge")?.map(age).transpose()?,
            crowded: take(map, "crowded")?
                .map(|v| crowded(v, per_second))
                .transpose()?,
            per_group: take(map, "perGroup")?.map(per_group).transpose()?,
        };
        let allowed = |set: bool, kinds: &[&str], name: &str| {
            if set && !kinds.contains(&kind.as_str()) {
                return Err(format!("{name}: only for {}", kinds.join(" and ")));
            }
            Ok(())
        };
        allowed(
            limits.max_age.is_some(),
            &["recent", "bucketsByKey", "outcomesByKey"],
            "maxAge",
        )?;
        allowed(limits.crowded.is_some(), &["bucketsByKey"], "crowded")?;
        allowed(limits.per_group.is_some(), &["outcomesByKey"], "perGroup")?;
        Ok(limits)
    }
}

/// `outcomesByKey` keeps keys by `maxAgeSeconds` (in contribution times):
/// `maxAge` is the same as a duration, converted by the time unit.
fn outcomes_max_age(map: &mut Map<String, Value>, per_second: i64) -> Result<(), String> {
    let Some(age) = take(map, "maxAge")? else {
        return Ok(());
    };
    if map.contains_key("maxAgeSeconds") {
        return Err("maxAge and maxAgeSeconds: write only one of them".into());
    }
    map.insert("maxAgeSeconds".into(), in_unit(&age, per_second)?.into());
    Ok(())
}

/// Option `name` taken out of `map` in any spelling; two spellings of one
/// option are refused.
fn take(map: &mut Map<String, Value>, name: &str) -> Result<Option<Value>, String> {
    let wanted = canonical(name);
    let keys: Vec<String> = (map.keys())
        .filter(|k| canonical(k) == wanted)
        .cloned()
        .collect();
    match keys.as_slice() {
        [] => Ok(None),
        [key] => Ok(map.remove(key)),
        _ => Err(format!("{name} is written twice: {}", keys.join(", "))),
    }
}

/// A duration in whole seconds: a number of seconds, or a number with
/// unit `s`, `m`, `h`, `d` or `y` (365 days); above 0.
pub fn seconds(value: &Value) -> Result<i64, String> {
    let bad = || format!("expected a duration such as 90d, 12h or seconds, got {value}");
    let (count, unit) = match value {
        Value::Number(n) => (n.as_i64().ok_or_else(bad)?, 1),
        Value::String(text) => {
            let text = text.trim();
            let split = text
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(text.len());
            let unit = match text[split..].trim() {
                "" | "s" => 1,
                "m" => 60,
                "h" => 3600,
                "d" => 86_400,
                "y" => 365 * 86_400,
                _ => return Err(bad()),
            };
            (text[..split].parse::<i64>().map_err(|_| bad())?, unit)
        }
        _ => return Err(bad()),
    };
    count.checked_mul(unit).filter(|s| *s > 0).ok_or_else(bad)
}

/// A duration in contribution times.
fn in_unit(value: &Value, per_second: i64) -> Result<i64, String> {
    seconds(value)?
        .checked_mul(per_second)
        .ok_or_else(|| format!("duration {value} is too long for the time unit"))
}

/// `crowded: {rows, maxAge}`.
fn crowded(value: Value, per_second: i64) -> Result<(usize, i64), String> {
    let Value::Object(mut map) = value else {
        return Err("crowded must be {rows, maxAge}".into());
    };
    let rows = take(&mut map, "rows")?
        .and_then(|r| r.as_u64())
        .filter(|r| *r > 0);
    let age = take(&mut map, "maxAge")?;
    match (rows, age, map.keys().next()) {
        (Some(rows), Some(age), None) => Ok((
            usize::try_from(rows).unwrap_or(usize::MAX),
            in_unit(&age, per_second)?,
        )),
        _ => Err("crowded must be {rows: <whole number above 0>, maxAge: <duration>}".into()),
    }
}

/// `perGroup: {by: <part index or list of them>, separator, n}`.
fn per_group(value: Value) -> Result<PerGroup, String> {
    let shape = "perGroup must be {by: <key part index or list>, separator: <text>, n: <above 0>}";
    let Value::Object(mut map) = value else {
        return Err(shape.into());
    };
    let index = |v: &Value| v.as_u64().and_then(|i| usize::try_from(i).ok());
    let parts = match take(&mut map, "by")? {
        Some(Value::Array(list)) if !list.is_empty() => list.iter().map(index).collect(),
        Some(one) => index(&one).map(|i| vec![i]),
        None => None,
    };
    let separator = match take(&mut map, "separator")? {
        Some(Value::String(text)) if !text.is_empty() => Some(text),
        _ => None,
    };
    let n = take(&mut map, "n")?
        .as_ref()
        .and_then(index)
        .filter(|n| *n > 0);
    match (parts, separator, n, map.keys().next()) {
        (Some(parts), Some(separator), Some(n), None) => Ok(PerGroup {
            parts,
            separator,
            n,
        }),
        _ => Err(shape.into()),
    }
}
