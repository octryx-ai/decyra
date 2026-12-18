//! Matrices in scripts: `matrix_spec(def)`, `matrix(spec[, rows])`,
//! `conform(value, spec)` and the methods. A spec given as a table (e.g.
//! from a `data` step) is compiled once per engine and kept with it.

use std::sync::Arc;

use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT};

use super::{Compare, Matrix, MatrixSpec};
use crate::kept::Kept;
use crate::loose::with_items;

type Out<T> = Result<T, Box<EvalAltResult>>;

#[derive(Default)]
struct Specs(Kept<MatrixSpec>);

impl Specs {
    fn of(&self, def: &Dynamic) -> Out<MatrixSpec> {
        if let Some(spec) = def.read_lock::<MatrixSpec>() {
            return Ok(spec.clone());
        }
        self.0.get(def, parse)
    }
}

fn parse(def: &Dynamic) -> Out<MatrixSpec> {
    let json = crate::convert::json(def)?;
    Ok(MatrixSpec::parse(&json)?)
}

/// A matrix of the rows of a list: each row a list by position, or a
/// record by column name (a column it does not name has its default);
/// `()` and other values give no rows.
fn of_rows(spec: MatrixSpec, rows: &Dynamic) -> Matrix {
    if let Some(m) = rows.read_lock::<Matrix>() {
        return conformed(&m, spec);
    }
    with_items(rows, |rows| {
        let mut m = Matrix::new(spec.clone());
        for row in rows {
            if m.full() {
                break;
            }
            if !m.push_record(row) {
                with_items(row, |values| m.push(values)).unwrap_or_else(|| m.push(&[]));
            }
        }
        m
    })
    .unwrap_or_else(|| Matrix::new(spec))
}

/// `m` itself when it has `spec`, else its rows stored anew.
fn conformed(m: &Matrix, spec: MatrixSpec) -> Matrix {
    if m.spec.same(&spec) {
        return m.clone();
    }
    Matrix::of_rows(spec, m.rows())
}

fn col(m: &Matrix, item: &str) -> Out<usize> {
    Ok(m.spec.column(item)?)
}

fn list(values: &Dynamic) -> Out<Array> {
    with_items(values, <[Dynamic]>::to_vec).ok_or_else(|| "expected a list of values".into())
}

#[allow(clippy::cast_precision_loss)]
fn float(n: usize) -> FLOAT {
    n as FLOAT
}

pub fn register(engine: &mut Engine) {
    let specs = Arc::new(Specs::default());
    let (a, b, c, d) = (specs.clone(), specs.clone(), specs.clone(), specs);
    engine
        .register_type_with_name::<MatrixSpec>("matrix_spec")
        .register_type_with_name::<Matrix>("matrix")
        .register_fn("matrix_spec", move |def: Dynamic| a.of(&def))
        .register_fn("matrix", move |def: Dynamic| -> Out<Matrix> {
            Ok(Matrix::new(b.of(&def)?))
        })
        .register_fn(
            "matrix",
            move |def: Dynamic, rows: Dynamic| -> Out<Matrix> { Ok(of_rows(c.of(&def)?, &rows)) },
        )
        .register_fn(
            "conform",
            move |value: Dynamic, def: Dynamic| -> Out<Matrix> { Ok(of_rows(d.of(&def)?, &value)) },
        );
    register_reads(engine);
    register_writes(engine);
}

type Cell = fn(&Matrix, usize, &Dynamic) -> Dynamic;

/// `name(item, v)` on a column: the column looked up, then `f`.
fn on_column(engine: &mut Engine, name: &str, f: Cell) {
    engine.register_fn(
        name,
        move |m: &mut Matrix, item: &str, v: Dynamic| -> Out<Dynamic> {
            Ok(f(m, col(m, item)?, &v))
        },
    );
}

fn register_reads(engine: &mut Engine) {
    on_column(engine, "value", Matrix::value);
    on_column(engine, "find", |m, c, v| {
        Dynamic::from_float(m.find(c, v, &Dynamic::from_float(1.0)))
    });
    on_column(engine, "count", |m, c, v| {
        Dynamic::from_float(float(m.count(c, v)))
    });
    engine
        .register_fn(
            "find_from",
            |m: &mut Matrix, item: &str, v: Dynamic, start: Dynamic| -> Out<FLOAT> {
                Ok(m.find(col(m, item)?, &v, &start))
            },
        )
        .register_fn("max", |m: &mut Matrix, item: &str| -> Out<FLOAT> {
            Ok(m.extreme(col(m, item)?, true))
        })
        .register_fn("min", |m: &mut Matrix, item: &str| -> Out<FLOAT> {
            Ok(m.extreme(col(m, item)?, false))
        })
        .register_fn("sum", |m: &mut Matrix, item: &str| -> Out<FLOAT> {
            Ok(m.sum(col(m, item)?))
        })
        .register_fn("len", |m: &mut Matrix| {
            INT::try_from(m.len()).unwrap_or(INT::MAX)
        })
        .register_fn("record_count", |m: &mut Matrix| float(m.len()))
        .register_fn("has_record", |m: &mut Matrix, rec: Dynamic| {
            m.has_record(&rec)
        })
        .register_fn("spec", |m: &mut Matrix| m.spec.clone())
        .register_fn("columns", |m: &mut Matrix| -> Array {
            m.spec.names().map(|n| n.clone().into()).collect()
        })
        .register_fn("rows", |m: &mut Matrix| -> Array {
            m.rows().map(|r| Dynamic::from_array(r.to_vec())).collect()
        })
        .register_fn("to_string", |m: &mut Matrix| {
            format!("matrix ({} rows)", m.len())
        });
}

fn register_writes(engine: &mut Engine) {
    engine
        .register_fn(
            "set",
            |m: &mut Matrix, item: &str, rec: Dynamic, v: Dynamic| -> Out<()> {
                m.set(col(m, item)?, &rec, &v);
                Ok(())
            },
        )
        .register_fn(
            "increase_by",
            |m: &mut Matrix, item: &str, rec: Dynamic, v: Dynamic| -> Out<()> {
                let c = col(m, item)?;
                let sum = crate::loose::num(&m.value(c, &rec)) + crate::loose::num(&v);
                m.set(c, &rec, &Dynamic::from_float(sum));
                Ok(())
            },
        )
        .register_fn(
            "add_cell",
            |m: &mut Matrix, item: &str, rec: Dynamic, delta: Dynamic| -> Out<()> {
                let c = col(m, item)?;
                m.add_cell(c, &rec, crate::loose::num(&delta));
                Ok(())
            },
        );
    register_deletes(engine);
    register_rows(engine);
    register_merges(engine);
}

fn register_deletes(engine: &mut Engine) {
    engine
        .register_fn(
            "remove_where",
            |m: &mut Matrix, item: &str, op: &str, v: Dynamic| -> Out<()> {
                m.remove_where(col(m, item)?, Compare::parse(op)?, &v);
                Ok(())
            },
        )
        .register_fn(
            "sort",
            |m: &mut Matrix, item: &str, descending: bool| -> Out<()> {
                m.sort(col(m, item)?, descending);
                Ok(())
            },
        )
        .register_fn("remove_record", |m: &mut Matrix, rec: Dynamic| {
            m.remove(&rec);
        })
        .register_fn("remove_from", |m: &mut Matrix, rec: Dynamic| {
            m.remove_from(&rec);
        })
        .register_fn("clear", Matrix::clear);
}

fn register_rows(engine: &mut Engine) {
    engine
        .register_fn(
            "set_record",
            |m: &mut Matrix, rec: Dynamic, values: Dynamic| -> Out<()> {
                m.set_record(&rec, &list(&values)?);
                Ok(())
            },
        )
        .register_fn(
            "set_record_or_append",
            |m: &mut Matrix, rec: Dynamic, values: Dynamic| -> Out<()> {
                m.set_record_or_append(&rec, &list(&values)?);
                Ok(())
            },
        )
        .register_fn(
            "insert_at",
            |m: &mut Matrix, rec: Dynamic, values: Dynamic| -> Out<()> {
                m.insert_at(&rec, &list(&values)?);
                Ok(())
            },
        )
        .register_fn(
            "append_record",
            |m: &mut Matrix, values: Dynamic| -> Out<()> {
                m.push(&list(&values)?);
                Ok(())
            },
        );
}

fn register_merges(engine: &mut Engine) {
    engine
        .register_fn(
            "insert_record",
            |m: &mut Matrix, item: &str, values: Dynamic| -> Out<()> {
                m.insert(col(m, item)?, &list(&values)?);
                Ok(())
            },
        )
        .register_fn("append_matrix", |m: &mut Matrix, other: Matrix| {
            for row in other.rows() {
                if m.full() {
                    break;
                }
                m.push(row);
            }
        })
        .register_fn(
            "insert_matrix",
            |m: &mut Matrix, item: &str, other: Matrix| -> Out<()> {
                let c = col(m, item)?;
                other.rows().for_each(|row| m.insert(c, row));
                Ok(())
            },
        );
}
