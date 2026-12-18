//! A script value as the table its JSON form gives (`Table::of` of
//! `scripts::json`), without building JSON: what a later step reads is the
//! same as after a round trip through JSON, bit for bit, but parts that are
//! tables already and need no change are shared, not copied. As in JSON,
//! NaN and ±inf become `()`, characters text, matrices lists of rows (whole
//! cells of `int` columns integers), and lists of floats float lists.

use rhai::{Array, Dynamic, ImmutableString};

use super::{Node, Table, record};

impl Table {
    /// The value a later step sees when `value` is handed on as JSON (a
    /// step's value), built without JSON. Fails where JSON fails.
    pub fn settle(value: &Dynamic) -> Result<Dynamic, String> {
        Ok(settled(value)?.unwrap_or_else(|| value.flatten_clone()))
    }
}

/// The settled form of `value`; `None` when `value` is its own settled form.
fn settled(value: &Dynamic) -> Result<Option<Dynamic>, String> {
    if value.is_shared() {
        let value = value.flatten_clone();
        return Ok(Some(settled(&value)?.unwrap_or(value)));
    }
    if value.is_unit() || value.is_bool() || value.is_int() || value.is_string() {
        return Ok(None);
    }
    if let Ok(f) = value.as_float() {
        return Ok((!f.is_finite()).then_some(Dynamic::UNIT));
    }
    if let Ok(c) = value.as_char() {
        return Ok(Some(ImmutableString::from(c.to_string()).into()));
    }
    if let Some(items) = value.read_lock::<Array>() {
        return Ok(Some(list(
            items.iter().map(owned).collect::<Result<_, _>>()?,
        )));
    }
    if let Some(map) = value.read_lock::<rhai::Map>() {
        return entries(map.iter().map(|(k, v)| (k.as_str(), v))).map(Some);
    }
    if let Some(state) = value.read_lock::<crate::defaults::State>() {
        return entries(state.entries()).map(Some);
    }
    if let Some(m) = value.read_lock::<crate::matrix::Matrix>() {
        let rows = m.rows().map(|r| row(m.spec(), r));
        return Ok(Some(Table::of_list(rows.collect::<Result<_, _>>()?)));
    }
    if let Some(table) = value.read_lock::<Table>() {
        return table_settled(&table);
    }
    // Types only serde converts (blobs, timestamps, small integer types).
    crate::convert::json(value).map(|json| Some(Table::of(&json)))
}

fn owned(value: &Dynamic) -> Result<Dynamic, String> {
    Ok(settled(value)?.unwrap_or_else(|| value.clone()))
}

/// A JSON array: a float list when every element is a float, as `Table::of`.
fn list(items: Vec<Dynamic>) -> Dynamic {
    if !items.is_empty() && items.iter().all(Dynamic::is_float) {
        let floats = items.iter().filter_map(|v| v.as_float().ok()).collect();
        return Table::of_floats(floats);
    }
    Table::of_list(items)
}

/// A JSON object: a record of the entries in key order.
fn entries<'a>(entries: impl Iterator<Item = (&'a str, &'a Dynamic)>) -> Result<Dynamic, String> {
    let (keys, values): (Vec<&str>, Vec<&Dynamic>) = entries.unzip();
    let values = values
        .into_iter()
        .map(owned)
        .collect::<Result<Vec<_>, _>>()?;
    let shape = record::shape(keys.iter().copied());
    Ok(Dynamic::from(Table(std::sync::Arc::new(Node::Record(
        shape.record(values.into_iter()),
    )))))
}

/// A matrix row as JSON writes it: whole cells of `int` columns integers.
fn row(spec: &crate::matrix::MatrixSpec, cells: &[Dynamic]) -> Result<Dynamic, String> {
    let cells = (cells.iter().enumerate())
        .map(|(i, v)| {
            let whole = spec.is_int(i).then(|| v.as_float().ok()).flatten();
            match whole.and_then(crate::loose::whole) {
                Some(int) => Ok(Dynamic::from_int(int)),
                None => owned(v),
            }
        })
        .collect::<Result<_, _>>()?;
    Ok(list(cells))
}

/// A table is shared as it is unless a value in it changes (a non-finite
/// float, a list of only floats, a record with missing keys).
fn table_settled(table: &Table) -> Result<Option<Dynamic>, String> {
    match &*table.0 {
        Node::Floats(values) if values.iter().all(|v| v.is_finite()) => Ok(None),
        Node::Floats(values) => {
            let items = values.iter().map(|v| Dynamic::from_float(*v));
            Ok(Some(list(
                items.map(|v| owned(&v)).collect::<Result<_, _>>()?,
            )))
        }
        Node::List(items) => {
            let changed = changes(items.iter())?;
            let floats = !items.is_empty() && items.iter().all(Dynamic::is_float);
            if changed.is_none() && !floats {
                return Ok(None);
            }
            Ok(Some(list(merge(items.iter(), changed))))
        }
        Node::Record(rec) => {
            let (_, slots) = rec.slots();
            let gaps = slots.iter().any(Option::is_none);
            match (changes(rec.iter().map(|(_, v)| v))?, gaps) {
                (None, false) => Ok(None),
                _ => entries(rec.iter().map(|(k, v)| (k.as_str(), v))).map(Some),
            }
        }
    }
}

/// The settled values in order when at least one of them changes.
fn changes<'a>(
    items: impl Iterator<Item = &'a Dynamic>,
) -> Result<Option<Vec<Option<Dynamic>>>, String> {
    let all = items.map(settled).collect::<Result<Vec<_>, _>>()?;
    Ok(all.iter().any(Option::is_some).then_some(all))
}

fn merge<'a>(
    items: impl Iterator<Item = &'a Dynamic>,
    changed: Option<Vec<Option<Dynamic>>>,
) -> Vec<Dynamic> {
    match changed {
        None => items.cloned().collect(),
        Some(changed) => (items.zip(changed))
            .map(|(old, new)| new.unwrap_or_else(|| old.clone()))
            .collect(),
    }
}
