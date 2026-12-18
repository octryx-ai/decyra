//! Reading a step's inputs: values by name from one or more records (a
//! later record wins a name, as `a += b` merges maps), lists of numbers,
//! texts. A record's field slots are looked up once per record shape and
//! kept, so a row of hundreds of names costs one pass per event.

use std::sync::{Arc, RwLock};

use decyra_values::table::{Fields, Table};
use rhai::{Dynamic, ImmutableString};

use crate::Fallible;

/// Shapes kept per name list before the cache starts over.
const SHAPES: usize = 16;

/// A record shape and the slot of each name in it.
type Known = (Arc<Fields>, Arc<[Option<usize>]>);

/// Names to read, in order; `None` reads as missing.
pub struct Names {
    names: Vec<Option<ImmutableString>>,
    slots: RwLock<Vec<Known>>,
}

/// The records of an input: a list of records or one.
pub fn records(value: &Dynamic) -> Vec<Dynamic> {
    match value.read_lock::<rhai::Array>() {
        Some(items) => items.clone(),
        None => vec![value.clone()],
    }
}

impl Names {
    pub fn new(names: &[Option<String>]) -> Self {
        let names = names
            .iter()
            .map(|n| n.as_deref().map(ImmutableString::from))
            .collect();
        Self {
            names,
            slots: RwLock::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The value of every name (`None` when no record has it).
    pub fn values(&self, records: &[Dynamic]) -> Fallible<Vec<Option<Dynamic>>> {
        let mut out: Vec<Option<Dynamic>> = vec![None; self.names.len()];
        for record in records {
            self.fill(record, &mut out)?;
        }
        Ok(out)
    }

    /// Every name as a number, Python's `float()` of what the records hold
    /// (missing and `()` NaN).
    pub fn floats(&self, records: &[Dynamic]) -> Fallible<Vec<f64>> {
        let values = self.values(records)?;
        (values.iter().enumerate())
            .map(|(i, v)| {
                v.as_ref()
                    .map_or(Ok(f64::NAN), float_of)
                    .map_err(|e| format!("'{}': {e}", self.names[i].as_deref().unwrap_or_default()))
            })
            .collect()
    }

    fn fill(&self, record: &Dynamic, out: &mut [Option<Dynamic>]) -> Fallible<()> {
        if let Some(table) = record.read_lock::<Table>() {
            let (fields, values) = table.slots().ok_or("expected a record, found a list")?;
            let slots = self.slots_of(fields)?;
            for (o, slot) in out.iter_mut().zip(slots.iter()) {
                if let Some(v) = slot.and_then(|s| values[s].as_ref()) {
                    *o = Some(v.clone());
                }
            }
            return Ok(());
        }
        if record.is_unit() {
            return Ok(());
        }
        let map = record.read_lock::<rhai::Map>().ok_or("expected a record")?;
        for (o, name) in out.iter_mut().zip(&self.names) {
            if let Some(v) = name.as_ref().and_then(|n| map.get(n.as_str())) {
                *o = Some(v.clone());
            }
        }
        Ok(())
    }

    fn slots_of(&self, fields: &Arc<Fields>) -> Fallible<Arc<[Option<usize>]>> {
        // Read-mostly: concurrent runs share the read lock; only a new
        // record shape takes the write lock.
        {
            let known = self.slots.read().map_err(|_| "slot cache poisoned")?;
            if let Some((_, slots)) = known.iter().find(|(f, _)| Arc::ptr_eq(f, fields)) {
                return Ok(Arc::clone(slots));
            }
        }
        let slots: Arc<[Option<usize>]> = self
            .names
            .iter()
            .map(|n| n.as_ref().and_then(|n| fields.slot(n)))
            .collect();
        let mut known = self.slots.write().map_err(|_| "slot cache poisoned")?;
        if known.len() >= SHAPES {
            known.clear();
        }
        known.push((Arc::clone(fields), Arc::clone(&slots)));
        Ok(slots)
    }
}

/// Python's `float()` of a value: numbers as they are, text trimmed and
/// parsed (invalid text fails), booleans 1 / 0, anything else NaN.
#[allow(clippy::cast_precision_loss)]
pub fn float_of(v: &Dynamic) -> Fallible<f64> {
    if let Some(text) = v.read_lock::<ImmutableString>() {
        return (text.trim().parse::<f64>())
            .map_err(|_| format!("'{}' is not a number", text.as_str()));
    }
    if let Ok(b) = v.as_bool() {
        return Ok(if b { 1.0 } else { 0.0 });
    }
    Ok(number(v))
}

/// A number; anything else (text, `()`) is NaN.
#[allow(clippy::cast_precision_loss)]
pub fn number(v: &Dynamic) -> f64 {
    v.as_float()
        .or_else(|_| v.as_int().map(|i| i as f64))
        .unwrap_or(f64::NAN)
}

/// A list of numbers (a list table, a script array); others count as NaN.
pub fn floats(value: &Dynamic) -> Fallible<Vec<f64>> {
    if let Some(t) = value.read_lock::<Table>() {
        if let Some(xs) = t.floats() {
            return Ok(xs.to_vec());
        }
        if t.slots().is_some() {
            return Err("expected a list of numbers, found a record".into());
        }
        return Ok(t.values().iter().map(number).collect());
    }
    let items = value
        .read_lock::<rhai::Array>()
        .ok_or("expected a list of numbers")?;
    Ok(items.iter().map(number).collect())
}

/// A non-empty text, else `None`.
pub fn text(v: &Dynamic) -> Option<ImmutableString> {
    v.read_lock::<ImmutableString>()
        .filter(|s| !s.is_empty())
        .map(|s| s.clone())
}

/// The text form of a value, written into `buf`: text as it is, a whole
/// number below 1e15 without a fraction (`3000`), other numbers in Rust's
/// shortest form, booleans `1` / `0`, anything else (missing, `()`) empty.
pub fn text_into(v: Option<&Dynamic>, buf: &mut String) {
    use std::fmt::Write as _;
    buf.clear();
    let Some(v) = v else { return };
    if let Some(text) = v.read_lock::<ImmutableString>() {
        buf.push_str(&text);
    } else if let Ok(b) = v.as_bool() {
        buf.push(if b { '1' } else { '0' });
    } else if let Ok(i) = v.as_int() {
        let _ = write!(buf, "{i}");
    } else if let Ok(x) = v.as_float() {
        #[allow(clippy::cast_possible_truncation, clippy::float_cmp)]
        let _ = if x == x.trunc() && x.abs() < 1e15 {
            write!(buf, "{}", x as i64)
        } else {
            write!(buf, "{x}")
        };
    }
}

/// A value as a number for comparisons: numbers as they are, text trimmed
/// and parsed, booleans 1 / 0; anything else (and text that is no number)
/// NaN.
pub fn number_or_nan(v: Option<&Dynamic>) -> f64 {
    v.map_or(f64::NAN, |v| float_of(v).unwrap_or(f64::NAN))
}
