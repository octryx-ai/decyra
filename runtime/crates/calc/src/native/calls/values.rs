use super::{Mode, ResultValue, V, number, size, string};
use crate::{lexer::Op, native::operators};
use decyra_values::native::{Record, Round};

pub(super) fn run(name: &str, args: &[V], mode: Mode, _: usize) -> ResultValue {
    match name {
        "LIST" => return Ok(V::List(args.into())),
        "RECORD" => return record(args),
        _ => {}
    }
    let first = &args[0];
    Ok(match name {
        "TO_NUM" => V::Float(first.num()),
        "TO_BOOL" => V::Bool(first.truth()),
        "TO_TEXT" => V::Text(first.text()),
        "TO_CATEGORY" => return category(first, &args[1], &args[2]),
        "NUM_IN" => V::Float(first.num_in(bound(&args[1]), bound(&args[2]))),
        "INT_IN" => {
            let round = args.get(3).map_or(Ok("truncate"), string)?;
            V::Float(first.int_in(number(&args[1])?, number(&args[2])?, Round::parse(round)?))
        }
        "COALESCE" => args
            .iter()
            .find(|v| !matches!(v, V::Blank))
            .cloned()
            .unwrap_or(V::Blank),
        "GET" => get(first, &args[1])
            .filter(|v| !matches!(v, V::Blank))
            .or_else(|| args.get(2))
            .cloned()
            .unwrap_or(V::Blank),
        "COUNT" => count(first),
        "FIRST" | "LAST" => pick(first, name == "FIRST"),
        "@IN" => return member(first, &args[1], mode),
        "IN" => return contains(first, &args[1..], mode),
        "ERROR" => return Err(string(first)?.into()),
        _ => return Err("unknown function".into()),
    })
}

fn record(args: &[V]) -> ResultValue {
    let mut result = Record::default();
    for pair in args.as_chunks::<2>().0 {
        result.set(string(&pair[0])?, pair[1].clone());
    }
    Ok(V::Record(result.sorted()))
}

fn bound(value: &V) -> Option<f64> {
    (!matches!(value, V::Blank)).then(|| value.num())
}

pub(super) fn count(v: &V) -> V {
    size(match v {
        V::Blank => 0,
        V::Matrix(m) => m.rows().len(),
        V::Record(r) => r.iter().count(),
        V::List(xs) => xs.len(),
        _ => 1,
    })
}

fn pick(value: &V, first: bool) -> V {
    match value {
        V::List(xs) => if first { xs.first() } else { xs.last() }
            .cloned()
            .unwrap_or(V::Blank),
        V::Matrix(m) => m
            .record(if first { 1 } else { m.rows().len() })
            .map_or(V::Blank, V::Record),
        _ => V::Blank,
    }
}

#[allow(clippy::cast_possible_truncation)]
pub(super) fn get<'a>(container: &'a V, key: &V) -> Option<&'a V> {
    match (container, key) {
        (V::Record(r), V::Text(k)) => r.get(k),
        (V::List(xs), V::Int(_) | V::Float(_)) => {
            xs.get(usize::try_from(key.num() as i64).ok()?.checked_sub(1)?)
        }
        _ => None,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn category(value: &V, choices: &V, default: &V) -> ResultValue {
    let V::List(xs) = choices else {
        return Err("expected a category list".into());
    };
    let index = if let V::Text(s) = value {
        if xs.iter().any(|v| matches!(v,V::Text(t) if s==t)) {
            return Ok(value.clone());
        }
        s.strip_prefix('-')
            .unwrap_or(s)
            .bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<i64>().ok())
            .flatten()
    } else {
        let x = value.num().trunc();
        (x.abs() < 9e18).then_some(x as i64)
    };
    Ok(index
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| xs.get(i))
        .unwrap_or(default)
        .clone())
}

fn contains(value: &V, items: &[V], mode: Mode) -> ResultValue {
    for item in items {
        let found = if mode.loose() {
            value.loose_eq(item)
        } else {
            matches!(
                operators::binary(Op::Eq, value, item, mode, 0)?,
                V::Bool(true)
            )
        };
        if found {
            return Ok(V::Bool(true));
        }
    }
    Ok(V::Bool(false))
}

fn member(value: &V, items: &V, mode: Mode) -> ResultValue {
    match items {
        V::Text(text) => Ok(V::Bool(text.contains(string(value)?))),
        V::List(xs) => contains(value, xs, mode),
        V::Blank => Ok(V::Bool(false)),
        V::Matrix(m) => {
            let rows = (1..=m.rows().len())
                .filter_map(|i| m.record(i).map(V::Record))
                .collect::<Vec<_>>();
            contains(value, &rows, mode)
        }
        _ => Err("expected a list or text".into()),
    }
}
