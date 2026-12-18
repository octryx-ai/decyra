//! Convert stored profile fields to ordered rows without a script adapter.
use super::{Mode, ResultValue, V};
use crate::profile_shape::{From, Read, Shape};
use decyra_values::native::Record;

pub(super) fn run(name: &str, args: &[V], _: Mode, _: usize) -> ResultValue {
    let field = &args[0];
    let rows = match name {
        "RECENT_ROWS" => {
            let V::List(columns) = &args[1] else {
                return Err("expected a list of columns".into());
            };
            recent(
                field,
                &columns
                    .iter()
                    .map(|v| v.text().to_string())
                    .collect::<Vec<_>>(),
            )
        }
        "OUTCOME_ROWS" => outcomes(field),
        "BUCKET_ROWS" => buckets(field),
        "PROFILE_ROWS" => return project(field, &args[1]),
        _ => return tables(field, &args[1]),
    };
    Ok(V::List(
        rows.into_iter().map(|r| V::List(r.into())).collect(),
    ))
}

fn array(value: &V) -> &[V] {
    if let V::List(xs) = value { xs } else { &[] }
}

fn fields(value: &V) -> Vec<(&str, &V)> {
    if let V::Record(r) = value {
        r.iter().collect()
    } else {
        Vec::new()
    }
}

fn field<'a>(value: &'a V, key: &str) -> Option<&'a V> {
    if let V::Record(r) = value {
        r.get(key)
    } else {
        None
    }
}

fn recent(value: &V, names: &[String]) -> Vec<Vec<V>> {
    let mut rows = Vec::new();
    for entry in array(value) {
        let parts = array(entry);
        let [time, id, payload, ..] = parts else {
            continue;
        };
        if parts.len() == 5 && !matches!(payload,V::Record(r) if r.iter().next().is_some()) {
            continue;
        }
        let mut row = vec![time.clone(), id.clone()];
        row.extend(
            names
                .iter()
                .map(|k| field(payload, k).cloned().unwrap_or(V::Blank)),
        );
        rows.push(row);
    }
    rows
}

fn outcomes(value: &V) -> Vec<Vec<V>> {
    let mut rows = Vec::new();
    for (key, cells) in fields(value) {
        let V::List(cells) = cells else {
            continue;
        };
        let mut row = vec![V::from(key)];
        for cell in cells.iter() {
            if let V::List(attrs) = cell {
                row.extend(
                    attrs
                        .iter()
                        .map(|v| array(v).get(1).cloned().unwrap_or(V::Blank)),
                );
            } else {
                row.push(cell.clone());
            }
        }
        rows.push(row);
    }
    let time = |row: &Vec<V>| row.get(2).map_or(f64::NEG_INFINITY, V::num);
    rows.sort_by(|a, b| {
        time(b)
            .total_cmp(&time(a))
            .then_with(|| b[0].text().cmp(&a[0].text()))
    });
    rows
}

fn buckets(value: &V) -> Vec<Vec<V>> {
    let mut rows = Vec::new();
    for (start, entries) in fields(value) {
        let Ok(start) = start.parse::<i64>() else {
            continue;
        };
        for (key, values) in fields(entries) {
            let V::List(values) = values else {
                continue;
            };
            let (cells, created) = match values.as_ref() {
                [cells @ .., V::List(meta)] => (
                    cells,
                    match meta.first() {
                        Some(V::Int(n)) => Some(*n),
                        _ => None,
                    },
                ),
                other => (other, None),
            };
            let mut row = vec![V::Int(start), V::from(key)];
            row.extend_from_slice(cells);
            rows.push(((start, created, key), row));
        }
    }
    rows.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    rows.into_iter().map(|(_, row)| row).collect()
}

fn tables(value: &V, layouts: &V) -> ResultValue {
    if !matches!(layouts, V::Record(_)) {
        return Err("expected a record of layouts".into());
    }
    let mut result = Record::default();
    let mut layouts = fields(layouts);
    layouts.sort_unstable_by_key(|(k, _)| *k);
    for (key, layout) in layouts {
        let table = field(layout, "table").map_or_else(|| key.into(), V::text);
        result.set(
            &table,
            project(field(value, key).unwrap_or(&V::Blank), layout)?,
        );
    }
    Ok(V::Record(result.sorted()))
}

fn text(spec: &V, key: &str) -> String {
    field(spec, key).map_or_else(String::new, |v| v.text().to_string())
}

fn names(spec: &V, key: &str) -> Vec<String> {
    array(field(spec, key).unwrap_or(&V::Blank))
        .iter()
        .map(|v| v.text().to_string())
        .collect()
}

type Columns = Vec<(From, bool)>;

fn columns(layout: &V, shape: &Shape<'_>) -> Result<(Columns, Vec<String>), String> {
    let mut payload = Vec::new();
    let mut cols = Vec::new();
    for col in array(field(layout, "columns").unwrap_or(&V::Blank)) {
        let name = if matches!(col, V::Record(_)) {
            text(col, "name")
        } else {
            col.text().to_string()
        };
        let source = shape
            .position(&text(col, "from"), &name)?
            .unwrap_or_else(|| {
                payload.push(name);
                From::At(1 + payload.len(), Read::AsStored)
            });
        cols.push((source, text(col, "as") == "number"));
    }
    Ok((cols, payload))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn project(value: &V, layout: &V) -> ResultValue {
    if !matches!(layout, V::Record(_)) {
        return Err("expected a layout record".into());
    }
    let kind = text(layout, "rows");
    let sums = field(layout, "sums").map_or(0., V::num) as usize;
    if sums > 1_000_000 {
        return Err(super::Fault::Limit("profile sums"));
    }
    let shape = Shape {
        rows: &kind,
        sums,
        outcomes: &names(layout, "outcomes"),
        attributes: &names(layout, "attributes"),
    };
    let (cols, payload) = columns(layout, &shape)?;
    if matches!(value, V::Blank) || kind == "stored" {
        return Ok(V::List(array(value).into()));
    }
    let rows = match kind.as_str() {
        "recent" => recent(value, &payload),
        "outcomesByKey" => outcomes(value),
        "bucketsByKey" => buckets(value),
        "counters" => counters(value),
        _ => return Err("unknown profile layout".into()),
    };
    let unit = field(layout, "timeUnit").map_or(1., V::num);
    let separator = text(layout, "keySeparator");
    Ok(V::List(
        rows.iter()
            .map(|row| {
                V::List(
                    cols.iter()
                        .map(|col| cell(row, col, unit, &separator))
                        .collect(),
                )
            })
            .collect(),
    ))
}

fn cell(row: &[V], (source, number): &(From, bool), unit: f64, separator: &str) -> V {
    let value = match source {
        From::At(i, read) => {
            let value = row.get(*i).unwrap_or(&V::Blank);
            match read {
                Read::Time => V::Float((value.num() / unit).trunc()),
                Read::Count if matches!(value, V::Blank) => V::Int(0),
                _ => value.clone(),
            }
        }
        From::KeyPart(i) => row
            .first()
            .unwrap_or(&V::Blank)
            .text()
            .split(separator)
            .nth(i.saturating_sub(1))
            .map_or(V::Blank, V::from),
    };
    if *number {
        V::Float(value.num())
    } else {
        value
    }
}

fn counters(value: &V) -> Vec<Vec<V>> {
    let mut counters = fields(value);
    counters.sort_unstable_by_key(|(k, _)| *k);
    counters
        .into_iter()
        .map(|(k, v)| vec![V::from(k), v.clone()])
        .collect()
}
