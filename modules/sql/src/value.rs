//! Columns as JSON values: the binary form PostgreSQL sends, for every type
//! the block maps. A type it does not map fails the step instead of being
//! turned into something else.

#[cfg(test)]
mod tests;

use std::error::Error;
use std::fmt::Write as _;

use serde_json::{Map, Number, Value};
use tokio_postgres::Row;
use tokio_postgres::types::{FromSql, Type};

/// Microseconds from the Unix epoch to PostgreSQL's own epoch, 2000-01-01.
const PG_EPOCH_MICROS: i64 = 946_684_800_000_000;

/// The raw bytes of a column, `None` for SQL NULL.
struct Raw<'a>(Option<&'a [u8]>);

impl<'a> FromSql<'a> for Raw<'a> {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn Error + Sync + Send>> {
        Ok(Self(Some(raw)))
    }

    fn from_sql_null(_ty: &Type) -> Result<Self, Box<dyn Error + Sync + Send>> {
        Ok(Self(None))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// One row as an object of column name to value; a repeated name keeps the
/// last value.
pub(crate) fn row(row: &Row) -> Result<Value, String> {
    let mut object = Map::with_capacity(row.columns().len());
    for (index, column) in row.columns().iter().enumerate() {
        let raw = row
            .try_get::<_, Raw>(index)
            .map_err(|e| format!("{}: {e}", column.name()))?;
        let value = decode(column.type_(), raw.0).map_err(|e| format!("{}: {e}", column.name()))?;
        object.insert(column.name().to_owned(), value);
    }
    Ok(Value::Object(object))
}

/// The value of one column of the given type.
pub(crate) fn decode(ty: &Type, raw: Option<&[u8]>) -> Result<Value, String> {
    let Some(raw) = raw else {
        return Ok(Value::Null);
    };
    match *ty {
        Type::BOOL => Ok(Value::Bool(raw.first().is_some_and(|byte| *byte != 0))),
        Type::INT2 => Ok(number(i64::from(i16::from_be_bytes(fixed(raw)?)))),
        Type::INT4 => Ok(number(i64::from(i32::from_be_bytes(fixed(raw)?)))),
        Type::INT8 => Ok(number(i64::from_be_bytes(fixed(raw)?))),
        Type::FLOAT4 => float(f64::from(f32::from_be_bytes(fixed(raw)?)), ty),
        Type::FLOAT8 => float(f64::from_be_bytes(fixed(raw)?), ty),
        Type::NUMERIC => numeric(raw).map(Value::String),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::CHAR => text(raw),
        Type::TIMESTAMP | Type::TIMESTAMPTZ => timestamp(raw).map(Value::String),
        Type::JSON => json(raw),
        Type::JSONB => jsonb(raw),
        ref other => Err(format!(
            "type {} is not mapped; cast it in the query, e.g. …::text",
            other.name()
        )),
    }
}

/// The first `N` bytes of a value, as the fixed-size type they are.
fn fixed<const N: usize>(raw: &[u8]) -> Result<[u8; N], String> {
    raw.get(..N)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| format!("a value of {} bytes, expected {N}", raw.len()))
}

fn number(value: i64) -> Value {
    Value::Number(Number::from(value))
}

/// A float as a JSON number; NaN and ±inf have no JSON form.
fn float(value: f64, ty: &Type) -> Result<Value, String> {
    Number::from_f64(value).map(Value::Number).ok_or_else(|| {
        format!(
            "the {} value {value} has no JSON form; cast it to text in the query",
            ty.name()
        )
    })
}

fn text(raw: &[u8]) -> Result<Value, String> {
    std::str::from_utf8(raw)
        .map(|text| Value::String(text.to_owned()))
        .map_err(|_| "the text is not UTF-8".to_owned())
}

fn json(raw: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(raw).map_err(|e| format!("the JSON is not valid: {e}"))
}

/// A `jsonb` value: a version byte, then the JSON text.
fn jsonb(raw: &[u8]) -> Result<Value, String> {
    match raw.split_first() {
        Some((1, text)) => json(text),
        _ => Err("unexpected jsonb".to_owned()),
    }
}

/// A timestamp as RFC 3339 in UTC. A timestamp without time zone is read as
/// UTC; `infinity` has no RFC 3339 form.
fn timestamp(raw: &[u8]) -> Result<String, String> {
    let micros = i64::from_be_bytes(fixed(raw)?);
    if micros == i64::MAX || micros == i64::MIN {
        return Err("infinity has no RFC 3339 form; filter it in the query".to_owned());
    }
    let unix = micros
        .checked_add(PG_EPOCH_MICROS)
        .ok_or_else(|| "the timestamp is out of range".to_owned())?;
    jiff::Timestamp::from_microsecond(unix)
        .map(|at| at.to_string())
        .map_err(|e| format!("the timestamp is out of range: {e}"))
}

/// A numeric in PostgreSQL's binary form (base 10000) as the text the server
/// writes for it.
fn numeric(raw: &[u8]) -> Result<String, String> {
    let header: [u8; 8] = fixed(raw)?;
    let word = |at: usize| i16::from_be_bytes([header[at], header[at + 1]]);
    let (count, weight, dscale) = (word(0), word(2), word(6));
    let sign = u16::from_be_bytes([header[4], header[5]]);
    if count < 0 || dscale < 0 || raw.len() != 8 + 2 * usize::from(count.unsigned_abs()) {
        return Err("unexpected numeric".to_owned());
    }
    match sign {
        0xC000 => return Ok("NaN".to_owned()),
        0xD000 => return Ok("Infinity".to_owned()),
        0xF000 => return Ok("-Infinity".to_owned()),
        _ => {}
    }
    let mut digits = Vec::with_capacity(usize::from(count.unsigned_abs()));
    for chunk in raw[8..].as_chunks::<2>().0 {
        let digit = i16::from_be_bytes([chunk[0], chunk[1]]);
        if !(0..10_000).contains(&digit) {
            return Err("unexpected numeric".to_owned());
        }
        digits.push(digit);
    }
    Ok(decimal(
        &digits,
        i64::from(weight),
        usize::from(dscale.unsigned_abs()),
        sign == 0x4000,
    ))
}

/// The digits of a numeric as text: the groups of four digits before the
/// decimal point, then exactly `dscale` digits after it.
fn decimal(digits: &[i16], weight: i64, dscale: usize, negative: bool) -> String {
    let group = |index: i64| {
        usize::try_from(index)
            .ok()
            .and_then(|index| digits.get(index).copied())
            .unwrap_or(0)
    };
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    // A value below 1 has no group before the point; leading zero groups of
    // a stored value are not written.
    let mut integer = String::new();
    if weight >= 0 {
        for index in 0..=weight {
            if index == 0 {
                integer.push_str(&group(0).to_string());
            } else {
                let _ = write!(integer, "{:04}", group(index));
            }
        }
    }
    let integer = integer.trim_start_matches('0');
    text.push_str(if integer.is_empty() { "0" } else { integer });
    if dscale > 0 {
        let mut fraction = String::new();
        let mut index = weight + 1;
        while fraction.len() < dscale {
            let _ = write!(fraction, "{:04}", group(index));
            index += 1;
        }
        text.push('.');
        text.push_str(&fraction[..dscale]);
    }
    text
}
