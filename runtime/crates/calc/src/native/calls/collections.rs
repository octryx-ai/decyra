use super::{
    Mode, ResultValue, V, number, string,
    values::{count, get},
    whole,
};
use crate::{formatting::wildcard, lexer::Op, native::operators};
use decyra_values::native::Record;

const MAX_ITEMS: usize = 1_000_000;

pub(super) fn run(name: &str, args: &[V], _: Mode, _: usize) -> ResultValue {
    match name {
        "SEQUENCE" => sequence(args),
        "CONCAT" => concat(args, false),
        "FLATTEN" => concat(list(&args[0])?, true),
        "FROM_ENTRIES" => from_entries(list(&args[0])?),
        "FIRST_WHERE" | "ROWS_WHERE" => select(name, args),
        "COMPACT" => compact(&args[0], matches!(args.get(1), Some(V::Bool(true)))),
        _ => fields(name, args),
    }
}

fn list(value: &V) -> Result<&[V], String> {
    match value {
        V::Blank => Ok(&[]),
        V::List(xs) => Ok(xs),
        _ => Err("expected a list".into()),
    }
}

#[allow(clippy::cast_precision_loss)]
fn sequence(args: &[V]) -> ResultValue {
    let n = usize::try_from(whole(&args[0])?.max(0)).map_err(|e| e.to_string())?;
    if n > MAX_ITEMS {
        return Err(super::Fault::Limit("sequence"));
    }
    let start = args.get(1).unwrap_or(&V::Int(1));
    let step = args.get(2).unwrap_or(&V::Int(1));
    let (x, delta) = (number(start)?, number(step)?);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let value = if let (V::Int(a), V::Int(b)) = (start, step) {
            let index = i64::try_from(i).map_err(|e| e.to_string())?;
            V::Int(
                b.checked_mul(index)
                    .and_then(|v| a.checked_add(v))
                    .ok_or("sequence overflow")?,
            )
        } else {
            V::Float(x + (i as f64) * delta)
        };
        out.push(value);
    }
    Ok(V::List(out.into()))
}

fn concat(items: &[V], flatten: bool) -> ResultValue {
    let mut out = Vec::new();
    for item in items {
        let part = if flatten && !matches!(item, V::List(_)) {
            std::slice::from_ref(item)
        } else {
            list(item)?
        };
        if out.len().saturating_add(part.len()) > MAX_ITEMS {
            return Err(super::Fault::Limit("list"));
        }
        out.extend_from_slice(part);
    }
    Ok(V::List(out.into()))
}

fn key(value: &V) -> Result<std::sync::Arc<str>, String> {
    let name = value.text();
    if name.is_empty() {
        Err("expected a nonempty key".into())
    } else {
        Ok(name)
    }
}

fn from_entries(items: &[V]) -> ResultValue {
    let mut record = Record::default();
    for item in items {
        let [k, v] = list(item)? else {
            return Err("expected a key and value".into());
        };
        record.set(&key(k)?, v.clone());
    }
    Ok(V::Record(record.sorted()))
}

fn fields(name: &str, args: &[V]) -> ResultValue {
    let mut record = match &args[0] {
        V::Record(r) => r.clone(),
        V::Blank => Record::default(),
        _ => return Err("expected a record".into()),
    };
    if name == "SET_FIELD" {
        record.set(&key(&args[1])?, args[2].clone());
        return Ok(V::Record(record.sorted()));
    }
    if matches!(name, "KEYS" | "ENTRIES") {
        let mut entries = record.iter().collect::<Vec<_>>();
        entries.sort_unstable_by_key(|(k, _)| *k);
        let values = entries.into_iter().map(|(k, v)| {
            if name == "KEYS" {
                V::from(k)
            } else {
                V::List([V::from(k), v.clone()].into())
            }
        });
        return Ok(V::List(values.collect()));
    }
    let mut patterns = Vec::new();
    for arg in &args[1..] {
        match arg {
            V::List(xs) => patterns.extend(xs.iter().map(V::text)),
            V::Blank => {}
            other => patterns.push(other.text()),
        }
    }
    let mut out = Record::default();
    for (k, v) in record.iter() {
        if patterns.iter().any(|p| wildcard(p, k)) == (name == "KEEP_KEYS") {
            out.set(k, v.clone());
        }
    }
    Ok(V::Record(out.sorted()))
}

fn compact(value: &V, empty: bool) -> ResultValue {
    let keep = |v: &V| {
        if empty {
            !matches!(count(v), V::Int(0))
        } else {
            !matches!(v, V::Blank)
        }
    };
    let mut result = Record::default();
    match value {
        V::List(xs) => return Ok(V::List(xs.iter().filter(|v| keep(v)).cloned().collect())),
        V::Blank => {}
        V::Record(r) => {
            for (key, v) in r.iter() {
                if keep(v) {
                    result.set(key, v.clone());
                }
            }
        }
        _ => return Err("expected list or record".into()),
    }
    Ok(V::Record(result.sorted()))
}

fn select(name: &str, args: &[V]) -> ResultValue {
    let first = name == "FIRST_WHERE";
    let pairs = args[1..].as_chunks::<2>();
    if first && !pairs.1.is_empty() {
        return Err("expected field and value pairs".into());
    }
    let matrix;
    let rows = if let V::Matrix(m) = &args[0] {
        matrix = (1..=m.rows().len())
            .filter_map(|i| m.record(i).map(V::Record))
            .collect::<Vec<_>>();
        &matrix[..]
    } else {
        list(&args[0])?
    };
    let mut out = Vec::new();
    for row in rows {
        if first {
            if pairs
                .0
                .iter()
                .all(|[k, v]| compare(Op::Eq, get(row, k).unwrap_or(&V::Blank), v))
            {
                return Ok(row.clone());
            }
        } else if holds(
            get(row, &args[1]).unwrap_or(&V::Blank),
            string(&args[2])?,
            args.get(3).unwrap_or(&V::Blank),
        )? {
            out.push(row.clone());
        }
    }
    Ok(if first { V::Blank } else { V::List(out.into()) })
}

fn compare(op: Op, a: &V, b: &V) -> bool {
    matches!(
        operators::binary(op, a, b, Mode::default(), 0),
        Ok(V::Bool(true))
    )
}

fn holds(cell: &V, op: &str, v: &V) -> Result<bool, String> {
    let blank = matches!(cell, V::Blank);
    Ok(match op {
        "eq" => compare(Op::Eq, cell, v),
        "ne" => !compare(Op::Eq, cell, v),
        "lt" => compare(Op::Lt, cell, v),
        "le" => compare(Op::Le, cell, v),
        "gt" => compare(Op::Gt, cell, v),
        "ge" => compare(Op::Ge, cell, v),
        "in" | "notIn" => {
            list(v)
                .unwrap_or_default()
                .iter()
                .any(|x| compare(Op::Eq, cell, x))
                == (op == "in")
        }
        "contains" => !blank && cell.text().contains(&*v.text()),
        "beginsWith" => !blank && cell.text().starts_with(&*v.text()),
        "endsWith" => !blank && cell.text().ends_with(&*v.text()),
        "blank" => blank,
        "notBlank" => !blank,
        _ => return Err(format!("unknown comparison {op}")),
    })
}
