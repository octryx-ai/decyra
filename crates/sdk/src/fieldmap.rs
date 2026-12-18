//! Field maps: which field of a source feeds which field of a target, and
//! as what type it is stored. One native call then moves hundreds of
//! values between two states, builds a block's input record from a state,
//! or writes a block's value back into a state, where a script would run
//! one assignment per field (`docs/concepts/formula-speed.md`).

mod entry;
mod rows;

use std::sync::Arc;

use rhai::{Dynamic, Engine, EvalAltResult};
use serde_json::Value;

use crate::defaults::State;
use crate::kept::Kept;
use crate::matrix::Matrix;
use crate::table::{Fields, Table};
use entry::{Entry, EntryDef, Store};

/// A compiled field map; clones share it.
#[derive(Clone)]
pub struct FieldMap(Arc<Inner>);

struct Inner {
    entries: Vec<Entry>,
    /// The target names, for records built from the map.
    fields: Arc<Fields>,
    /// Slot in `fields` per entry.
    slots: Vec<usize>,
    /// Whether an entry writes a matrix (only into a state).
    matrices: bool,
}

impl FieldMap {
    /// Reads `[{from, to, type, …}]` (`to` defaults to a `from` name;
    /// without `type` a value is moved as it is); every problem names the
    /// entry.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let defs: Vec<EntryDef> =
            serde_json::from_value(value.clone()).map_err(|e| format!("field map: {e}"))?;
        let entries = (defs.into_iter())
            .map(Entry::parse)
            .collect::<Result<Vec<_>, _>>()?;
        let fields = Fields::new(entries.iter().map(|e| e.to.as_str()));
        let slots = (entries.iter())
            .map(|e| fields.slot(&e.to).unwrap_or_default())
            .collect();
        let matrices = (entries.iter()).any(|e| matches!(e.store, Store::Matrix(_)));
        Ok(Self(Arc::new(Inner {
            entries,
            fields,
            slots,
            matrices,
        })))
    }

    pub fn len(&self) -> usize {
        self.0.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.entries.is_empty()
    }
}

/// Every field of a record or map into `target`, as it is.
fn set_all(target: &mut State, source: &Dynamic) -> Out<()> {
    if let Some(table) = source.read_lock::<Table>() {
        let (fields, values) = table.slots().ok_or("set_fields: expected a record")?;
        for (name, v) in fields.names().iter().zip(values) {
            if let Some(v) = v {
                target.set(name, v.clone());
            }
        }
        return Ok(());
    }
    let map = source
        .read_lock::<rhai::Map>()
        .ok_or("set_fields: expected a record")?;
    for (name, v) in map.iter() {
        target.set(name, v.clone());
    }
    Ok(())
}

/// Like `copy`, but an entry whose source value is missing (`()`) is
/// skipped: the target keeps its value. A matrix entry replaces the rows
/// of the matrix in its field.
fn store(target: &mut State, source: &Dynamic, map: &FieldMap) -> Out<()> {
    for e in &map.0.entries {
        let v = e.from.read(source);
        if v.is_unit() {
            continue;
        }
        let Store::Matrix(cells) = &e.store else {
            target.set(&e.to, e.value(&v));
            continue;
        };
        let spec = (target.get(&e.to).read_lock::<Matrix>())
            .map(|m| m.spec().clone())
            .ok_or_else(|| format!("field map '{}': the field holds no matrix", e.to))?;
        let m = rows::matrix(spec, &v, cells.as_deref());
        target.set(&e.to, Dynamic::from(m));
    }
    Ok(())
}

/// A record with one field per entry (`to`), read with `get`.
fn record(get: impl Fn(&entry::Source) -> Dynamic, map: &FieldMap) -> Out<Dynamic> {
    let inner = &*map.0;
    if inner.matrices {
        return Err("field map: a matrix entry writes into a state (store_from)".into());
    }
    let mut values = vec![None; inner.fields.len()];
    for (e, slot) in inner.entries.iter().zip(&inner.slots) {
        values[*slot] = Some(e.value(&get(&e.from)));
    }
    Ok(Table::record(inner.fields.clone(), Arc::new(values)))
}

type Out<T> = Result<T, Box<EvalAltResult>>;

fn parse(def: &Dynamic) -> Out<FieldMap> {
    let json = crate::scripts::json(def)?;
    Ok(FieldMap::parse(&json)?)
}

/// `field_map(def)`, `source.fields_record(map)`, `target.set_fields(record)`,
/// `target.store_from(value, map)`. A state as an argument other than the
/// first would be copied, so a state is read as the first argument.
pub(crate) fn register(engine: &mut Engine) {
    let kept: Arc<Kept<FieldMap>> = Arc::default();
    let of = move |def: &Dynamic| -> Out<FieldMap> {
        if let Some(map) = def.read_lock::<FieldMap>() {
            return Ok(map.clone());
        }
        kept.get(def, parse)
    };
    let (a, b, c, d) = (of.clone(), of.clone(), of.clone(), of);
    engine
        .register_type_with_name::<FieldMap>("field_map")
        .register_fn("field_map", move |def: Dynamic| a(&def))
        .register_fn("set_fields", |s: &mut State, record: Dynamic| {
            set_all(s, &record)
        })
        .register_fn(
            "fields_record",
            move |s: &mut State, def: Dynamic| -> Out<Dynamic> {
                record(|from| from.read_with(|name| s.get(name)), &b(&def)?)
            },
        )
        .register_fn(
            "store_from",
            move |s: &mut State, value: Dynamic, def: Dynamic| -> Out<()> {
                store(s, &value, &c(&def)?)
            },
        )
        .register_fn(
            "fields_record",
            move |source: Dynamic, def: Dynamic| -> Out<Dynamic> {
                record(|from| from.read(&source), &d(&def)?)
            },
        )
        .register_fn("len", |m: &mut FieldMap| {
            rhai::INT::try_from(m.len()).unwrap_or(rhai::INT::MAX)
        });
}
