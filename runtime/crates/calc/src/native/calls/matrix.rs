//! Matrix edits return a new value. Unchanged rows stay shared.
use super::{Mode, ResultValue, V, number, string, values::get};
use crate::{formatting::wildcard, typed::TypeDef};
use decyra_values::native::Matrix;

fn matrix(value: &V) -> Result<&Matrix, String> {
    if let V::Matrix(m) = value {
        Ok(m)
    } else {
        Err("expected a matrix".into())
    }
}

fn column(m: &Matrix, key: &V) -> Result<usize, String> {
    let name = string(key)?;
    m.column(name)
        .ok_or_else(|| format!("unknown column '{name}'"))
}

fn cells(value: &V) -> Result<&[V], String> {
    if let V::List(xs) = value {
        Ok(xs)
    } else {
        Err("expected a list of cells".into())
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn position(value: &V) -> usize {
    value.num().trunc() as usize
}

#[allow(clippy::cast_precision_loss)]
fn count(n: usize) -> V {
    V::Float(n as f64)
}

pub(super) fn run(name: &str, args: &[V], _: Mode, _: usize) -> ResultValue {
    if name == "MATRIX" {
        return build(&args[0], args.get(1).unwrap_or(&V::Blank));
    }
    if name == "COLUMN_VALUES" && !matches!(args[0], V::Matrix(_)) {
        let rows = if matches!(args[0], V::Blank) {
            &[][..]
        } else {
            cells(&args[0])?
        };
        return Ok(V::List(
            rows.iter()
                .map(|row| get(row, &args[1]).cloned().unwrap_or(V::Blank))
                .collect(),
        ));
    }
    let m = matrix(&args[0])?;
    let rows = m.rows().len();
    match name {
        "RECORD_COUNT" => Ok(count(rows)),
        "HAS_RECORD" => Ok(V::Bool((1..=rows).contains(&position(&args[1])))),
        "VALUE" | "COLUMN_VALUES" | "MATRIX_COUNT" | "COUNT_PATTERN" | "FIND" | "FIND_FROM"
        | "LOOKUP" | "EXISTS_IN" => read(m, name, args),
        _ => edit(m.clone(), name, args),
    }
}

fn build(spec: &V, rows: &V) -> ResultValue {
    let mut m = TypeDef::matrix(&spec.to_json())?;
    match rows {
        V::Matrix(_) => m = m.conform(rows),
        V::List(items) => {
            for item in items.iter() {
                match item {
                    V::List(row) => m.push(row),
                    V::Record(row) => m.push_record(row),
                    _ => m.push(&[]),
                }
            }
        }
        _ => {}
    }
    Ok(V::Matrix(m))
}

fn read(m: &Matrix, name: &str, args: &[V]) -> ResultValue {
    let col = column(m, &args[1])?;
    if name == "COLUMN_VALUES" {
        return Ok(V::List(m.rows().map(|row| row[col].clone()).collect()));
    }
    let value = &args[2];
    Ok(match name {
        "VALUE" => m
            .value(col, position(value))
            .cloned()
            .ok_or("missing column")?,
        "MATRIX_COUNT" => count(m.rows().filter(|row| row[col].loose_eq(value)).count()),
        "COUNT_PATTERN" => pattern_count(m, col, string(value)?, args.get(3))?,
        "EXISTS_IN" => V::Bool(m.find(col, value, 1).is_some()),
        "LOOKUP" => {
            let other = column(m, &args[3])?;
            m.find(col, value, 1)
                .and_then(|i| m.get(other, i))
                .or_else(|| args.get(4))
                .cloned()
                .unwrap_or(V::Blank)
        }
        _ => count(
            m.find(col, value, args.get(3).map_or(1, position))
                .unwrap_or(0),
        ),
    })
}

fn pattern_count(m: &Matrix, col: usize, pattern: &str, flag: Option<&V>) -> ResultValue {
    let insensitive = match flag {
        Some(V::Bool(b)) => *b,
        None => false,
        _ => return Err("expected boolean flag".into()),
    };
    let normalize = |s: &str| {
        if insensitive {
            s.to_lowercase()
        } else {
            s.to_owned()
        }
    };
    let pattern = normalize(pattern);
    Ok(count(
        m.rows()
            .filter(|row| wildcard(&pattern, &normalize(&row[col].text())))
            .count(),
    ))
}

fn edit(mut m: Matrix, name: &str, args: &[V]) -> ResultValue {
    match name {
        "CLEAR_MATRIX" => m.truncate(0),
        "APPEND_RECORD" => m.push(cells(&args[1])?),
        "APPEND_MATRIX" => {
            for row in matrix(&args[1])?.rows() {
                m.push(row);
            }
        }
        "SET_RECORD" | "INSERT_RECORD_AT" | "REMOVE_RECORD" | "REMOVE_RECORDS_FROM" => {
            edit_row(&mut m, name, position(&args[1]), args.get(2))?;
        }
        _ => {
            let col = column(&m, &args[1])?;
            match name {
                "INSERT_RECORD" => m.insert_ordered(col, cells(&args[2])?)?,
                "INSERT_MATRIX" => {
                    for row in matrix(&args[2])?.rows() {
                        m.insert_ordered(col, row)?;
                    }
                }
                "SET" => {
                    m.set(col, position(&args[2]), &args[3]);
                }
                "MATRIX_ADD" => {
                    m.add_cell(col, position(&args[2]), number(&args[3])?);
                }
                "REMOVE_WHERE" => remove(&mut m, col, string(&args[2])?, &args[3])?,
                _ => return Err("unknown matrix edit".into()),
            }
        }
    }
    Ok(V::Matrix(m))
}

fn edit_row(m: &mut Matrix, name: &str, i: usize, value: Option<&V>) -> Result<(), String> {
    let len = m.rows().len();
    match name {
        "REMOVE_RECORD" => {
            m.remove(i);
        }
        "REMOVE_RECORDS_FROM" => {
            if (1..=len).contains(&i) {
                m.truncate(i - 1);
            }
        }
        _ => {
            let row = cells(value.ok_or("missing cells")?)?;
            if name == "INSERT_RECORD_AT" {
                m.insert_at(i, row);
            } else if i == len + 1 {
                m.push(row);
            } else {
                m.set_record(i, row);
            }
        }
    }
    Ok(())
}

fn remove(m: &mut Matrix, col: usize, op: &str, value: &V) -> Result<(), String> {
    let matches: fn(&V, &V) -> bool = match op {
        "lt" => V::loose_lt,
        "le" => |a, b| !b.loose_lt(a),
        "gt" => |a, b| b.loose_lt(a),
        "ge" => |a, b| !a.loose_lt(b),
        "eq" => V::loose_eq,
        "ne" => |a, b| !a.loose_eq(b),
        _ => return Err("unknown matrix comparison".into()),
    };
    m.retain(|row| !matches(&row[col], value));
    Ok(())
}
