//! `SEQUENCE`, `CONCAT`, `FLATTEN`, `LOOKUP`, `EXISTS_IN`, `COLUMN_VALUES`.

use decyra_values::as_array;
use rhai::{Array, Dynamic, Engine, FLOAT, INT};

use super::{Res, column, matrix, whole};
use crate::numbers::Num;
use crate::runtime::{fail, kind};

/// Longest list SEQUENCE builds.
const MAX_SEQUENCE: INT = 1_000_000;

fn sequence(n: Dynamic, start: Dynamic, step: Dynamic) -> Res<Array> {
    let n = whole(&n, "SEQUENCE")?;
    if n > MAX_SEQUENCE {
        return fail("SEQUENCE: at most 1000000 items");
    }
    let (start, step) = (Num::of(&start, "SEQUENCE")?, Num::of(&step, "SEQUENCE")?);
    Ok((0..n.max(0))
        .map(|i| match (start, step) {
            (Num::Int(first), Num::Int(by)) => Dynamic::from_int(first + i * by),
            #[allow(clippy::cast_precision_loss)]
            (first, by) => Dynamic::from_float(first.float() + i as FLOAT * by.float()),
        })
        .collect())
}

fn concat(lists: Array) -> Res<Array> {
    let mut out = Array::new();
    for (i, list) in lists.iter().enumerate() {
        if list.is_unit() {
            continue;
        }
        let Some(items) = as_array(list) else {
            return fail(&format!(
                "CONCAT: argument {} needs a list, got {}",
                i + 1,
                kind(list)
            ));
        };
        out.extend(items);
    }
    Ok(out)
}

fn flatten(x: Dynamic) -> Res<Array> {
    if x.is_unit() {
        return Ok(Array::new());
    }
    let Some(items) = as_array(&x) else {
        return fail(&format!("FLATTEN needs a list, got {}", kind(&x)));
    };
    let mut out = Array::with_capacity(items.len());
    for item in items {
        match as_array(&item) {
            Some(inner) => out.extend(inner),
            None => out.push(item),
        }
    }
    Ok(out)
}

fn lookup(
    m: Dynamic,
    key_col: Dynamic,
    key: Dynamic,
    col: Dynamic,
    default: Dynamic,
) -> Res<Dynamic> {
    let m = matrix(&m, "LOOKUP")?;
    let keys = column(&m, &key_col, "LOOKUP")?;
    let values = column(&m, &col, "LOOKUP")?;
    let rec = m.find(keys, &key, &Dynamic::from_float(1.0));
    Ok(if rec > 0.0 {
        m.value(values, &Dynamic::from_float(rec))
    } else {
        default
    })
}

fn exists_in(m: Dynamic, col: Dynamic, value: Dynamic) -> Res<bool> {
    let m = matrix(&m, "EXISTS_IN")?;
    let c = column(&m, &col, "EXISTS_IN")?;
    Ok(m.find(c, &value, &Dynamic::from_float(1.0)) > 0.0)
}

fn column_values(m: Dynamic, col: Dynamic) -> Res<Array> {
    if m.read_lock::<decyra_values::matrix::Matrix>().is_none() {
        let rows = crate::values::items(m)?;
        return Ok(rows
            .iter()
            .map(|row| crate::values::get(row, &col))
            .collect());
    }
    let m = matrix(&m, "COLUMN_VALUES")?;
    let c = column(&m, &col, "COLUMN_VALUES")?;
    Ok(m.rows().map(|row| row[c].clone()).collect())
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_sequence", sequence)
        .register_fn("formula_concat", concat)
        .register_fn("formula_flatten", flatten)
        .register_fn("formula_lookup", lookup)
        .register_fn("formula_exists_in", exists_in)
        .register_fn("formula_column_values", column_values);
}
