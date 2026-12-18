//! Run-time helpers for records, lists, errors and NaN: `formula_get`,
//! `formula_items` (what lambdas loop over), `formula_count`, `formula_sum`,
//! `formula_error`, the NaN tests and `formula_compact` for set outputs.

use decyra_values::matrix::Matrix;
use decyra_values::{Table, as_array, as_map};
use rhai::{Array, Dynamic, Engine, FLOAT, INT, ImmutableString, Map};

use crate::numbers::Num;
use crate::runtime::{Out, fail, kind};

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_error", |message: Dynamic| -> Out {
            let text = message
                .read_lock::<ImmutableString>()
                .map(|s| s.to_string());
            fail(&text.unwrap_or_else(|| format!("ERROR needs text, got {}", kind(&message))))
        })
        .register_fn(
            "formula_get",
            |c: Dynamic, key: Dynamic, default: Dynamic| {
                let found = get(&c, &key);
                if found.is_unit() { default } else { found }
            },
        )
        .register_fn("formula_items", items)
        .register_fn("formula_count", |x: Dynamic| count(&x))
        .register_fn("formula_sum", |xs: Array| sum(&xs))
        .register_fn("formula_nan", || FLOAT::NAN)
        .register_fn("formula_isnan", |x: Dynamic| {
            x.as_float().is_ok_and(FLOAT::is_nan)
        })
        .register_fn("formula_isfinite", |x: Dynamic| {
            x.is_int() || x.as_float().is_ok_and(FLOAT::is_finite)
        })
        .register_fn("formula_nan_to_num", |x: Dynamic, replacement: Dynamic| {
            let finite = x.is_int() || x.as_float().is_ok_and(FLOAT::is_finite);
            if finite { x } else { replacement }
        })
        .register_fn("formula_compact", |record: Map| -> Map {
            record.into_iter().filter(|(_, v)| !v.is_unit()).collect()
        });
}

/// A record's field (text key) or a list's item (1-based position).
pub(crate) fn get(container: &Dynamic, key: &Dynamic) -> Dynamic {
    if let Some(name) = key.read_lock::<ImmutableString>() {
        if let Some(table) = container.read_lock::<Table>() {
            return table.get(&name);
        }
        let map = container.read_lock::<Map>();
        return map
            .and_then(|m| m.get(name.as_str()).cloned())
            .unwrap_or_default();
    }
    let Some(position) = Num::get(key) else {
        return Dynamic::UNIT;
    };
    #[allow(clippy::cast_possible_truncation)]
    let index = match position {
        Num::Int(i) => i,
        Num::Float(f) => f.trunc() as INT,
    } - 1;
    if index < 0 {
        return Dynamic::UNIT;
    }
    if let Some(table) = container.read_lock::<Table>() {
        return table.at(index).unwrap_or_default();
    }
    let list = container.read_lock::<Array>();
    let at = usize::try_from(index).ok();
    list.and_then(|l| at.and_then(|i| l.get(i).cloned()))
        .unwrap_or_default()
}

// Rhai hands native functions their arguments by value.
#[allow(clippy::needless_pass_by_value)]
/// The items a lambda goes through: a list's items, a matrix's rows as
/// records by column name; blank has none.
pub(crate) fn items(x: Dynamic) -> Result<Array, Box<rhai::EvalAltResult>> {
    if x.is_unit() {
        return Ok(Array::new());
    }
    if let Some(m) = x.read_lock::<Matrix>() {
        return Ok(crate::matrices::records(&m));
    }
    as_array(&x).map_or_else(|| fail(&format!("needs a list, got {}", kind(&x))), Ok)
}

pub(crate) fn count(x: &Dynamic) -> INT {
    let n = if x.is_unit() {
        0
    } else if let Some(m) = x.read_lock::<Matrix>() {
        m.len()
    } else if let Some(list) = as_array(x) {
        list.len()
    } else if let Some(record) = as_map(x) {
        record.len()
    } else {
        1
    };
    INT::try_from(n).unwrap_or(INT::MAX)
}

/// Integers while the sum is whole and fits, else floats.
fn sum(xs: &Array) -> Out {
    let mut total = Dynamic::from_int(0);
    for x in xs {
        match as_array(x) {
            Some(items) => {
                for item in &items {
                    total = add(&total, item)?;
                }
            }
            None => total = add(&total, x)?,
        }
    }
    Ok(total)
}

fn add(a: &Dynamic, b: &Dynamic) -> Out {
    let (x, y) = (Num::of(a, "SUM")?, Num::of(b, "SUM")?);
    if let (Num::Int(x), Num::Int(y)) = (x, y)
        && let Some(v) = x.checked_add(y)
    {
        return Ok(Dynamic::from_int(v));
    }
    Ok(Dynamic::from_float(x.float() + y.float()))
}

/// The Rhai that ends a set: its record of `outputs`, blank ones left out
/// (`formula_compact`) unless `keep_blank`.
pub(crate) fn set_record(outputs: &[String], keep_blank: bool) -> String {
    let fields: Vec<String> = (outputs.iter())
        .map(|o| format!("{}: v_{o}", crate::translate::string(o)))
        .collect();
    let compact = if keep_blank { "" } else { "formula_compact" };
    format!("{compact}(#{{{}}}) }}", fields.join(", "))
}
