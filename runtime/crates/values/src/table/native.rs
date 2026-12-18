//! Adapt typed Calc input to the compatibility engine during migration.

use super::{Node, Table, record};
use crate::DecyraValue as V;
use rhai::Dynamic;
use std::sync::Arc;

impl Table {
    /// `from_native_input` accepts the JSON domain only. Matrix inputs require a schema.
    pub fn from_native_input(value: &V) -> Result<Dynamic, String> {
        match value {
            V::Blank => Ok(Dynamic::UNIT),
            V::Bool(b) => Ok(Dynamic::from_bool(*b)),
            V::Int(i) => Ok(Dynamic::from_int(*i)),
            V::Float(x) => Ok(Dynamic::from_float(*x)),
            V::Text(s) => Ok(Dynamic::from(s.to_string())),
            V::List(items)
                if !items.is_empty() && items.iter().all(|v| matches!(v, V::Float(_))) =>
            {
                Ok(Self::of_floats(items.iter().map(V::num).collect()))
            }
            V::List(items) => items
                .iter()
                .map(Self::from_native_input)
                .collect::<Result<Vec<_>, _>>()
                .map(Self::of_list),
            V::Record(fields) => {
                let shape = record::shape(fields.iter().map(|(k, _)| k));
                let values = fields
                    .iter()
                    .map(|(_, v)| Self::from_native_input(v))
                    .collect::<Result<Vec<_>, _>>()?;
                let record = shape.record(values.into_iter());
                Ok(Dynamic::from(Self(Arc::new(Node::Record(record)))))
            }
            V::Matrix(_) => Err("typed matrix cannot be passed as raw input".into()),
        }
    }
}

fn number(v: f64) -> V {
    if v.is_finite() { V::Float(v) } else { V::Blank }
}

fn fields<'a>(pairs: impl Iterator<Item = (&'a str, &'a Dynamic)>) -> Result<V, String> {
    let mut record = crate::native::Record::default();
    for (key, value) in pairs {
        record.set(key, Table::to_native(value)?);
    }
    Ok(V::Record(record))
}

impl Table {
    pub fn native_field(value: &Dynamic, key: &str) -> Result<V, String> {
        if let Some(table) = value.read_lock::<Self>()
            && let Node::Record(record) = &*table.0
        {
            return record.get(key).map_or(Ok(V::Blank), Self::to_native);
        }
        let map = value
            .read_lock::<rhai::Map>()
            .ok_or("expected node record")?;
        map.get(key).map_or(Ok(V::Blank), Self::to_native)
    }

    /// Preserve JSON number semantics at the processor boundary.
    pub fn to_native(value: &Dynamic) -> Result<V, String> {
        if value.is_unit() {
            return Ok(V::Blank);
        }
        if let Ok(b) = value.as_bool() {
            return Ok(V::Bool(b));
        }
        if let Ok(i) = value.as_int() {
            return Ok(V::Int(i));
        }
        if let Ok(f) = value.as_float() {
            return Ok(number(f));
        }
        if let Some(s) = value.read_lock::<rhai::ImmutableString>() {
            return Ok(V::from(s.as_str()));
        }
        if let Some(table) = value.read_lock::<Self>() {
            return match &*table.0 {
                Node::Record(record) => fields(record.iter().map(|(key, v)| (key.as_str(), v))),
                Node::Floats(values) => Ok(V::List(values.iter().copied().map(number).collect())),
                Node::List(values) => list(values),
            };
        }
        if let Some(map) = value.read_lock::<rhai::Map>() {
            return fields(map.iter().map(|(key, v)| (key.as_str(), v)));
        }
        if let Some(values) = value.read_lock::<rhai::Array>() {
            return list(&values);
        }
        Ok(V::from(&crate::convert::json(value)?))
    }

    pub fn model_input(value: &V) -> Result<Dynamic, String> {
        match value {
            V::Float(n) if !n.is_finite() => Ok(Dynamic::UNIT),
            V::List(values) => values
                .iter()
                .map(Self::model_input)
                .collect::<Result<_, _>>()
                .map(Dynamic::from_array),
            V::Record(record) => record
                .iter()
                .map(|(name, v)| Ok((name.into(), Self::model_input(v)?)))
                .collect::<Result<_, String>>()
                .map(Dynamic::from_map),
            V::Matrix(m) => m
                .rows()
                .map(|row| {
                    m.columns()
                        .iter()
                        .zip(row)
                        .map(|(column, cell)| {
                            column.export_int(cell).map_or_else(
                                || Self::model_input(cell),
                                |i| Ok(Dynamic::from_int(i)),
                            )
                        })
                        .collect::<Result<_, String>>()
                        .map(Dynamic::from_array)
                })
                .collect::<Result<_, String>>()
                .map(Dynamic::from_array),
            _ => Self::from_native_input(value),
        }
    }
}

fn list(values: &[Dynamic]) -> Result<V, String> {
    values
        .iter()
        .map(Table::to_native)
        .collect::<Result<_, _>>()
        .map(V::List)
}
