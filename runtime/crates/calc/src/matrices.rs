//! Native matrices as pure formula functions (`formula_value`,
//! `formula_insert_record`, …): the same `Matrix` methods scripts call, a
//! change on a copy whose rows are shared until it changes.

use decyra_values::as_array;
use decyra_values::matrix::{Compare, Matrix};
use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, ImmutableString, Map};

use crate::numbers::Num;
use crate::runtime::{Out, fail, kind};

type Res<T> = Result<T, Box<EvalAltResult>>;

fn matrix(x: &Dynamic, what: &str) -> Res<Matrix> {
    x.read_lock::<Matrix>().map_or_else(
        || fail(&format!("{what} needs a matrix, got {}", kind(x))),
        |m| Ok(m.clone()),
    )
}

fn column(m: &Matrix, name: &Dynamic, what: &str) -> Res<usize> {
    let name = name.read_lock::<ImmutableString>().map(|s| s.to_string());
    let name = name.ok_or_else(|| format!("formula: {what} needs a column name"))?;
    Ok(m.spec().column(&name)?)
}

fn values(x: &Dynamic, what: &str) -> Res<Array> {
    as_array(x).map_or_else(|| fail(&format!("{what} needs a list of values")), Ok)
}

/// The rows as records by column name, for lambdas.
pub fn records(m: &Matrix) -> Array {
    let names: Vec<ImmutableString> = m.spec().names().cloned().collect();
    m.rows()
        .map(|row| {
            let record: Map = (names.iter().cloned().map(Into::into))
                .zip(row.iter().cloned())
                .collect();
            Dynamic::from_map(record)
        })
        .collect()
}

/// `MAX(matrix, column)` / `MIN(matrix, column)`; `None` for other lists.
pub fn column_extreme(xs: &Array, most: bool) -> Option<Out> {
    let [m, name] = xs.as_slice() else {
        return None;
    };
    let m = m.read_lock::<Matrix>()?;
    let what = if most { "MAX" } else { "MIN" };
    Some(column(&m, name, what).map(|c| Dynamic::from_float(m.extreme(c, most))))
}

#[allow(clippy::cast_precision_loss)]
fn float(n: usize) -> FLOAT {
    n as FLOAT
}

pub fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_value", |m: Dynamic, c: Dynamic, rec: Dynamic| {
            let m = matrix(&m, "VALUE")?;
            Ok::<_, Box<EvalAltResult>>(m.value(column(&m, &c, "VALUE")?, &rec))
        })
        .register_fn("formula_find", |m: Dynamic, c: Dynamic, v: Dynamic| {
            let m = matrix(&m, "FIND")?;
            Ok::<_, Box<EvalAltResult>>(m.find(column(&m, &c, "FIND")?, &v, &Dynamic::from(1.0)))
        })
        .register_fn(
            "formula_find_from",
            |m: Dynamic, c: Dynamic, v: Dynamic, start: Dynamic| -> Res<FLOAT> {
                let m = matrix(&m, "FIND_FROM")?;
                Ok(m.find(column(&m, &c, "FIND_FROM")?, &v, &start))
            },
        )
        .register_fn("formula_record_count", |m: Dynamic| -> Res<FLOAT> {
            Ok(float(matrix(&m, "RECORD_COUNT")?.len()))
        });
    register_counts(engine);
    register_writes(engine);
}

fn register_counts(engine: &mut Engine) {
    engine
        .register_fn(
            "formula_matrix_count",
            |m: Dynamic, c: Dynamic, v: Dynamic| -> Res<FLOAT> {
                let m = matrix(&m, "MATRIX_COUNT")?;
                Ok(float(m.count(column(&m, &c, "MATRIX_COUNT")?, &v)))
            },
        )
        .register_fn(
            "formula_has_record",
            |m: Dynamic, rec: Dynamic| -> Res<bool> {
                Ok(matrix(&m, "HAS_RECORD")?.has_record(&rec))
            },
        )
        .register_fn(
            "formula_count_pattern",
            |m: Dynamic, c: Dynamic, pat: Dynamic, ci: Dynamic| -> Res<FLOAT> {
                let m = matrix(&m, "COUNT_PATTERN")?;
                let col = column(&m, &c, "COUNT_PATTERN")?;
                let pat = pat
                    .read_lock::<ImmutableString>()
                    .map(|s| s.to_string())
                    .ok_or_else(|| {
                        format!(
                            "formula: COUNT_PATTERN needs a text pattern, got {}",
                            kind(&pat)
                        )
                    })?;
                let ci = ci.as_bool().map_err(|_| {
                    format!(
                        "formula: COUNT_PATTERN needs a boolean flag, got {}",
                        kind(&ci)
                    )
                })?;
                Ok(float(m.count_pattern(col, &pat, ci)))
            },
        );
}

fn register_writes(engine: &mut Engine) {
    engine
        .register_fn(
            "formula_insert_record",
            |m: Dynamic, c: Dynamic, v: Dynamic| {
                let mut m = matrix(&m, "INSERT_RECORD")?;
                let col = column(&m, &c, "INSERT_RECORD")?;
                m.insert(col, &values(&v, "INSERT_RECORD")?);
                Ok::<_, Box<EvalAltResult>>(m)
            },
        )
        .register_fn("formula_append_record", |m: Dynamic, v: Dynamic| {
            let mut m = matrix(&m, "APPEND_RECORD")?;
            m.push(&values(&v, "APPEND_RECORD")?);
            Ok::<_, Box<EvalAltResult>>(m)
        });
    register_cells(engine);
}

fn register_cells(engine: &mut Engine) {
    engine
        .register_fn(
            "formula_set",
            |m: Dynamic, c: Dynamic, rec: Dynamic, v: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "SET")?;
                let col = column(&m, &c, "SET")?;
                m.set(col, &rec, &v);
                Ok(m)
            },
        )
        .register_fn("formula_remove_record", |m: Dynamic, rec: Dynamic| {
            let mut m = matrix(&m, "REMOVE_RECORD")?;
            m.remove(&rec);
            Ok::<_, Box<EvalAltResult>>(m)
        })
        .register_fn("formula_append_matrix", |m: Dynamic, other: Dynamic| {
            let mut m = matrix(&m, "APPEND_MATRIX")?;
            for row in matrix(&other, "APPEND_MATRIX")?.rows() {
                m.push(row);
            }
            Ok::<_, Box<EvalAltResult>>(m)
        })
        .register_fn(
            "formula_insert_matrix",
            |m: Dynamic, c: Dynamic, other: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "INSERT_MATRIX")?;
                let col = column(&m, &c, "INSERT_MATRIX")?;
                matrix(&other, "INSERT_MATRIX")?
                    .rows()
                    .for_each(|row| m.insert(col, row));
                Ok(m)
            },
        );
    register_row_edits(engine);
    register_deletes(engine);
}

fn register_row_edits(engine: &mut Engine) {
    engine
        .register_fn(
            "formula_matrix_add",
            |m: Dynamic, c: Dynamic, rec: Dynamic, delta: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "MATRIX_ADD")?;
                let col = column(&m, &c, "MATRIX_ADD")?;
                let d = Num::of(&delta, "MATRIX_ADD")?.float();
                m.add_cell(col, &rec, d);
                Ok(m)
            },
        )
        .register_fn(
            "formula_set_record",
            |m: Dynamic, rec: Dynamic, v: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "SET_RECORD")?;
                m.set_record_or_append(&rec, &values(&v, "SET_RECORD")?);
                Ok(m)
            },
        )
        .register_fn(
            "formula_insert_record_at",
            |m: Dynamic, rec: Dynamic, v: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "INSERT_RECORD_AT")?;
                m.insert_at(&rec, &values(&v, "INSERT_RECORD_AT")?);
                Ok(m)
            },
        );
}

fn register_deletes(engine: &mut Engine) {
    engine
        .register_fn(
            "formula_remove_records_from",
            |m: Dynamic, rec: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "REMOVE_RECORDS_FROM")?;
                m.remove_from(&rec);
                Ok(m)
            },
        )
        .register_fn(
            "formula_remove_where",
            |m: Dynamic, c: Dynamic, op: Dynamic, v: Dynamic| -> Res<Matrix> {
                let mut m = matrix(&m, "REMOVE_WHERE")?;
                let col = column(&m, &c, "REMOVE_WHERE")?;
                let op_str = op
                    .read_lock::<ImmutableString>()
                    .map(|s| s.to_string())
                    .ok_or_else(|| {
                        format!(
                            "formula: REMOVE_WHERE needs a compare operator, got {}",
                            kind(&op)
                        )
                    })?;
                let cmp =
                    Compare::parse(&op_str).map_err(|e| format!("formula: REMOVE_WHERE: {e}"))?;
                m.remove_where(col, cmp, &v);
                Ok(m)
            },
        )
        .register_fn("formula_clear_matrix", |m: Dynamic| -> Res<Matrix> {
            let mut m = matrix(&m, "CLEAR_MATRIX")?;
            m.clear();
            Ok(m)
        });
}
