//! `PROFILE_ROWS(field, layout)` and `PROFILE_TABLES(value, layouts)`: a
//! stored profile field as a table in the column order a layout gives —
//! what a reader function per field wrote with a lambda and positions.
//! The layout is data: `rows` (the field's kind: `recent`, `outcomesByKey`,
//! `bucketsByKey`, `counters`), `timeUnit`, `keySeparator`, `outcomes` and
//! `attributes` (their stored order), `sums` (sums per bucket) and
//! `columns`, each a name (a payload field or an attribute, as stored) or
//! `{name, from, as}`. `from` words: `time`, `id`, `key`, `key.N`, `first`,
//! `last`, `count`, `<Outcome>.first|last|count`, `bucket`, `n`, `sum.N`,
//! `<Outcome>.n`, `<Outcome>.sum.N`, `value`. Times are
//! `TRUNC(COALESCE(x, 0) / timeUnit)`, counts `COALESCE(x, 0)`, `as:
//! number` is `TO_NUM`.

use decyra_values::{as_array, as_map};
use rhai::{Array, Dynamic, Engine, FLOAT, ImmutableString, Map};

use super::Res;

use crate::profile_shape::{From, Read, Shape};
use crate::runtime::{fail, kind};

/// One column of a layout: where its value comes from.
pub(super) struct Column {
    from: From,
    number: bool,
}

struct Layout {
    rows: String,
    unit: FLOAT,
    separator: String,
    columns: Vec<Column>,
    /// For `recent`: the payload fields its reader is asked for.
    payload: Vec<Dynamic>,
}

fn text(v: Option<&Dynamic>) -> String {
    v.map_or_else(String::new, |v| decyra_values::loose::text(v).to_string())
}

fn list(map: &Map, key: &str) -> Vec<String> {
    (map.get(key).and_then(as_array).unwrap_or_default().iter())
        .map(|v| text(Some(v)))
        .collect()
}

impl Layout {
    fn of(layout: &Dynamic) -> Res<Self> {
        let Some(map) = as_map(layout) else {
            return fail(&format!(
                "PROFILE_ROWS: the layout is a record, got {}",
                kind(layout)
            ));
        };
        let rows = text(map.get("rows"));
        let sums = map.get("sums").map_or(0.0, decyra_values::loose::num);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let sums = sums.max(0.0) as usize;
        let (outcomes, attributes) = (list(&map, "outcomes"), list(&map, "attributes"));
        let shape = Shape {
            rows: &rows,
            outcomes: &outcomes,
            attributes: &attributes,
            sums,
        };
        let (columns, payload) = columns(&map, &shape)?;
        Ok(Self {
            unit: map.get("timeUnit").map_or(1.0, decyra_values::loose::num),
            separator: text(map.get("keySeparator")),
            rows,
            columns,
            payload,
        })
    }
}

/// The columns of a layout and, for `recent`, the payload fields they read.
fn columns(map: &Map, shape: &Shape<'_>) -> Res<(Vec<Column>, Vec<Dynamic>)> {
    let (mut columns, mut payload) = (Vec::new(), Vec::new());
    for c in map.get("columns").and_then(as_array).unwrap_or_default() {
        let (name, from, number) = match as_map(&c) {
            Some(spec) => (
                text(spec.get("name")),
                text(spec.get("from")),
                text(spec.get("as")) == "number",
            ),
            None => (text(Some(&c)), String::new(), false),
        };
        let from = if let Some(f) = shape.position(&from, &name)? {
            f
        } else {
            payload.push(Dynamic::from(ImmutableString::from(name.as_str())));
            From::At(1 + payload.len(), Read::AsStored)
        };
        columns.push(Column { from, number });
    }
    Ok((columns, payload))
}

/// The rows the field's kind reads, as lists.
fn raw(field: Dynamic, layout: &Layout) -> Res<Array> {
    Ok(match layout.rows.as_str() {
        "recent" => decyra_values::rows::recent_rows(field, layout.payload.clone()),
        "outcomesByKey" => decyra_values::rows::outcome_rows(field),
        "bucketsByKey" => decyra_values::rows::bucket_rows(field),
        "counters" => (as_map(&field).unwrap_or_default().into_iter())
            .map(|(k, v)| {
                Dynamic::from_array(vec![Dynamic::from(ImmutableString::from(k.as_str())), v])
            })
            .collect(),
        other => {
            return fail(&format!(
                "PROFILE_ROWS: rows `{other}`: recent, outcomesByKey, bucketsByKey, counters or stored"
            ));
        }
    })
}

fn cell(row: &Array, c: &Column, layout: &Layout) -> Dynamic {
    let value = match &c.from {
        From::At(i, read) => {
            let v = row.get(*i).cloned().unwrap_or_default();
            match read {
                Read::Count if v.is_unit() => Dynamic::from_int(0),
                Read::AsStored | Read::Count => v,
                Read::Time => {
                    let t = if v.is_unit() {
                        0.0
                    } else {
                        decyra_values::loose::num(&v)
                    };
                    Dynamic::from_float((t / layout.unit).trunc())
                }
            }
        }
        From::KeyPart(n) => {
            let key = text(row.first());
            // A part the key does not have stays blank.
            (key.split(layout.separator.as_str())
                .nth(n.saturating_sub(1)))
            .map_or(Dynamic::UNIT, |part| {
                Dynamic::from(ImmutableString::from(part))
            })
        }
    };
    if c.number {
        Dynamic::from_float(decyra_values::loose::num(&value))
    } else {
        value
    }
}

fn profile_rows(field: Dynamic, layout: Dynamic) -> Res<Array> {
    let layout = Layout::of(&layout)?;
    if field.is_unit() {
        return Ok(Array::new());
    }
    if layout.rows == "stored" {
        return Ok(as_array(&field).unwrap_or_default());
    }
    let rows = raw(field, &layout)?;
    Ok((rows.iter())
        .map(|r| {
            let row = as_array(r).unwrap_or_default();
            Dynamic::from_array(
                layout
                    .columns
                    .iter()
                    .map(|c| cell(&row, c, &layout))
                    .collect(),
            )
        })
        .collect())
}

/// `PROFILE_TABLES(value, layouts)`: `{table: rows}` for each field the
/// layouts name (`{<field>: {table, …layout}}`); a blank value gives every
/// table empty.
fn profile_tables(value: Dynamic, layouts: Dynamic) -> Res<Map> {
    let Some(layouts) = as_map(&layouts) else {
        return fail(&format!(
            "PROFILE_TABLES: the layouts are a record, got {}",
            kind(&layouts)
        ));
    };
    let value = as_map(&value).unwrap_or_default();
    let mut out = Map::new();
    for (field, layout) in layouts {
        let table = as_map(&layout)
            .and_then(|l| l.get("table").map(|t| text(Some(t))))
            .unwrap_or_else(|| field.to_string());
        let rows = profile_rows(
            value.get(field.as_str()).cloned().unwrap_or_default(),
            layout,
        )?;
        out.insert(table.into(), Dynamic::from_array(rows));
    }
    Ok(out)
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_profile_rows", profile_rows)
        .register_fn("formula_profile_tables", profile_tables);
}
