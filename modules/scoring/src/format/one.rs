//! One value as `numbers` writes it.

use rhai::Dynamic;
use serde::Deserialize;

use crate::kern::f32r;
use crate::tables::Fallible;

/// How a number is written.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Numbers {
    #[default]
    AsIs,
    Float32,
    Repr,
    /// The text of `str(float(f'{x:.6g}'))`.
    G6,
}

/// One value as `numbers` writes it; an `exact` name keeps its number.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn one(numbers: Numbers, v: &Dynamic, exact: bool) -> Fallible<Dynamic> {
    if numbers == Numbers::AsIs {
        let nan = v.as_float().is_ok_and(f64::is_nan);
        return Ok(if nan { Dynamic::UNIT } else { v.clone() });
    }
    if numbers == Numbers::G6 && !exact {
        return g6(v);
    }
    let x = if let Ok(b) = v.as_bool() {
        if b { 1.0 } else { 0.0 }
    } else if let Ok(i) = v.as_int() {
        i as f64
    } else if let Ok(x) = v.as_float() {
        x
    } else {
        return Ok(v.clone());
    };
    if x.is_nan() {
        return Ok(Dynamic::UNIT);
    }
    Ok(match (numbers, exact) {
        (Numbers::Float32, false) => Dynamic::from_float(short32(x)?),
        (Numbers::Repr, false) => Dynamic::from(decyra_sdk::py_repr(x)),
        _ => Dynamic::from_float(x),
    })
}

/// `numbers: g6`: a number as the text of `str(float(f'{x:.6g}'))`, an
/// integer as `str(int)`, a boolean as `true` / `false`; NaN is `()`,
/// text stays text.
fn g6(v: &Dynamic) -> Fallible<Dynamic> {
    if let Ok(b) = v.as_bool() {
        return Ok(Dynamic::from(if b { "true" } else { "false" }));
    }
    if let Ok(i) = v.as_int() {
        return Ok(Dynamic::from(i.to_string()));
    }
    let Ok(x) = v.as_float() else {
        return Ok(v.clone());
    };
    if x.is_nan() {
        return Ok(Dynamic::UNIT);
    }
    let text = decyra_sdk::py_format(x, ".6g")?;
    let back = text.parse::<f64>().map_err(|e| format!("'{text}': {e}"))?;
    Ok(Dynamic::from(decyra_sdk::py_repr(back)))
}

/// `float(f'{np.float32(x):.9g}')`.
fn short32(x: f64) -> Fallible<f64> {
    let text = decyra_sdk::py_format(f32r(x), ".9g")?;
    text.parse::<f64>().map_err(|e| format!("'{text}': {e}"))
}
