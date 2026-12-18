//! `FORMAT_NUMBER`, `PARSE_JSON`, `TO_JSON`, `IP_NUMBER`: numbers as plain
//! decimal text, JSON text and values, IP addresses as numbers.

use decyra_values::{as_array, as_map};
use rhai::{Dynamic, Engine, FLOAT, ImmutableString};

use super::{Res, text_of};
use crate::runtime::fail;

fn text(s: String) -> Dynamic {
    Dynamic::from(ImmutableString::from(s))
}

/// `FORMAT_NUMBER(x, max_decimals, [rounding])`: no exponent; the digits
/// of the shortest text that reads back as `x`, and when it has more
/// decimals, the exact binary value rounded to that many (`halfUp`: ties
/// away from zero, `halfEven`: to the even digit) — as Java's
/// `DecimalFormat`. Trailing zeros and point removed; a value that rounds
/// to zero has no sign.
#[allow(clippy::cast_possible_truncation)]
fn format_number(x: Dynamic, decimals: Dynamic, rounding: Dynamic) -> Res<Dynamic> {
    let n = match decimals
        .as_int()
        .ok()
        .or_else(|| decimals.as_float().ok().map(|f| f as i64))
    {
        Some(n @ 0..=15) => u32::try_from(n).unwrap_or(0),
        _ => return fail("FORMAT_NUMBER: max_decimals is a whole number from 0 to 15"),
    };
    let rule = rounding
        .read_lock::<ImmutableString>()
        .map(|t| t.to_string());
    let even = match rule.as_deref() {
        None if rounding.is_unit() => false,
        Some("halfUp") => false,
        Some("halfEven") => true,
        _ => return fail("FORMAT_NUMBER: rounding is \"halfUp\" or \"halfEven\""),
    };
    let Some(x) = number_of(&x) else {
        return Ok(Dynamic::UNIT);
    };
    let shortest = format!("{}", x.abs());
    let decimals = shortest.split_once('.').map_or(0, |(_, f)| f.len());
    if decimals <= n as usize && x.abs() < 1e30 {
        let sign = if x < 0.0 { "-" } else { "" };
        return Ok(text(format!("{sign}{shortest}")));
    }
    let Some(scaled) = round_exact(x.abs(), n, even) else {
        return Ok(Dynamic::UNIT);
    };
    Ok(text(write_scaled(scaled, n as usize, x < 0.0)))
}

/// The number a value stands for: blank, a list or record, a text that is
/// no number, or a value that is not finite gives none.
fn number_of(x: &Dynamic) -> Option<FLOAT> {
    let v: FLOAT = if x.is_unit() || x.is_array() || x.is_map() {
        return None;
    } else if let Some(t) = x.read_lock::<ImmutableString>() {
        t.trim().parse().ok()?
    } else {
        decyra_values::loose::num(x)
    };
    v.is_finite().then_some(v)
}

use crate::formatting::{round_exact, write_scaled};

/// `PARSE_JSON(text, [fallback])`: the value JSON text stands for; blank or
/// empty → blank; not JSON → `fallback`.
fn parse_json(t: Dynamic, fallback: Dynamic) -> Res<Dynamic> {
    if t.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let t = text_of(&t, "PARSE_JSON")?;
    if t.trim().is_empty() {
        return Ok(Dynamic::UNIT);
    }
    match serde_json::from_str::<serde_json::Value>(&t) {
        Ok(value) => Ok(decyra_values::convert::dynamic(&value)?),
        Err(_) => Ok(fallback),
    }
}

/// `TO_JSON(value, [keys])`: compact JSON; a record's fields in its order,
/// or with `keys` only those fields, in the order of the keys.
fn to_json(value: Dynamic, keys: Dynamic) -> Res<Dynamic> {
    let json = |v: &Dynamic| decyra_values::convert::json(v).map_err(|e| format!("TO_JSON: {e}"));
    if keys.is_unit() {
        return Ok(text(json(&value)?.to_string()));
    }
    let Some(record) = as_map(&value) else {
        return fail("TO_JSON with keys needs a record");
    };
    let keys = as_array(&keys).unwrap_or_else(|| vec![keys.clone()]);
    let mut out = String::from("{");
    for key in keys.iter().filter(|k| !k.is_unit()) {
        let key = decyra_values::loose::text(key).to_string();
        let Some(v) = record.get(key.as_str()) else {
            continue;
        };
        if out.len() > 1 {
            out.push(',');
        }
        out.push_str(&serde_json::Value::String(key).to_string());
        out.push(':');
        out.push_str(&json(v)?.to_string());
    }
    out.push('}');
    Ok(text(out))
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_format_number", format_number)
        .register_fn("formula_parse_json", parse_json)
        .register_fn("formula_to_json", to_json)
        .register_fn("formula_ip_number", super::ip::ip_number);
}
