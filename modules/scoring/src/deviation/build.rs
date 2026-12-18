//! Building a variant's deviation model from the step's tables (shared:
//! the typed tables are `Arc`s from the table cache).

use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde_json::Value;

use super::methods::{Method, Robust, Select};
use super::{DeviationConfig, Kind, Model};
use crate::json;
use crate::read::Names;
use crate::stats::{Knots, Tail};
use crate::tables::{Fallible, Tables};

struct Of<'t, 'c, 'a> {
    tables: &'t Tables<'c, 'a>,
    i: usize,
}

impl Of<'_, '_, '_> {
    fn get<T: Send + Sync + 'static>(
        &self,
        name: &str,
        v: Option<&Value>,
        build: impl Fn(&Value) -> Fallible<T>,
    ) -> Fallible<Arc<T>> {
        let v = v
            .as_ref()
            .ok_or_else(|| format!("deviation needs `{name}`"))?;
        Ok(Arc::clone(&self.tables.each(name, v, build)?[self.i]))
    }

    fn maybe<T: Send + Sync + 'static>(
        &self,
        name: &str,
        v: Option<&Value>,
        build: impl Fn(&Value) -> Fallible<T>,
    ) -> Fallible<Option<Arc<T>>> {
        v.map(|_| self.get(name, v, build)).transpose()
    }
}

/// The model of variant `i`.
pub(super) fn model(
    c: &DeviationConfig,
    tables: &Tables<'_, '_>,
    i: usize,
) -> Fallible<Arc<Model>> {
    let of = Of { tables, i };
    let method = match c.method {
        Kind::Knots => Method::Knots {
            tables: of.get("knots", c.tables.as_ref(), |v| {
                json::list(v)?.iter().map(Knots::parse).collect()
            })?,
            positions: of.get("positions", c.positions.as_ref(), json::indices)?,
            beyond: of.get("beyond", c.beyond.as_ref(), json::floats)?,
        },
        Kind::Tail => Method::Tail {
            tables: of.get("tails", c.tables.as_ref(), Tail::list)?,
            select: of
                .maybe("select", c.select.as_ref(), select)?
                .unwrap_or_else(|| Arc::new(Select::InOrder)),
        },
        Kind::Standard => Method::Standard {
            center: of.get("center", c.center.as_ref(), json::floats)?,
            scale: of.get("scale", c.scale.as_ref(), json::floats)?,
            flags: c.flags,
        },
        Kind::Robust => Method::Robust(Box::new(robust(c, &of)?)),
    };
    check(&method)?;
    let names = of
        .maybe("columns", c.columns.as_ref(), json::names)?
        .map(|n| Names::new(&n));
    if let (Some(names), Some(width)) = (&names, method.width())
        && names.len() != width
    {
        return Err(format!(
            "deviation: {} columns, the tables have {width}",
            names.len()
        ));
    }
    let top = of.maybe("top", c.top.as_ref(), json::index)?.map(|k| *k);
    Ok(Arc::new(Model { names, method, top }))
}

fn select(v: &Value) -> Fallible<Select> {
    let Some(map) = v.as_object() else {
        return Ok(Select::Fixed(json::indices(v)?));
    };
    let by = (map.iter())
        .map(|(k, ix)| Ok((k.clone(), json::indices(ix)?)))
        .collect::<Fallible<FxHashMap<_, _>>>()?;
    Ok(Select::ByContext(by))
}

fn components_by(v: &Value) -> Fallible<FxHashMap<String, Vec<Vec<f64>>>> {
    (v.as_object().ok_or("expected a map of components")?.iter())
        .map(|(k, rows)| Ok((k.clone(), json::rows(rows)?)))
        .collect()
}

fn robust(c: &DeviationConfig, of: &Of<'_, '_, '_>) -> Fallible<Robust> {
    let center = of.get("center", c.center.as_ref(), json::floats)?;
    let log1p = of
        .maybe("log1p", c.log1p.as_ref(), json::bools)?
        .unwrap_or_else(|| Arc::new(vec![false; center.len()]));
    Ok(Robust {
        scale: of.get("scale", c.scale.as_ref(), json::floats)?,
        log1p,
        center,
        limit: c.limit.unwrap_or(f64::INFINITY),
        components: of.maybe("components", c.components.as_ref(), json::rows)?,
        by_context: of
            .maybe("components-by", c.components_by.as_ref(), components_by)?
            .unwrap_or_default(),
    })
}

/// Lengths that must agree.
fn check(method: &Method) -> Fallible<()> {
    let fail = |what: &str| Err(format!("deviation: {what} differ in length"));
    match method {
        Method::Knots {
            tables,
            positions,
            beyond,
        } if tables.len() != positions.len() || beyond.len() != positions.len() => {
            fail("tables, positions and beyond")
        }
        Method::Standard { center, scale, .. } if center.len() != scale.len() => {
            fail("center and scale")
        }
        Method::Robust(r) if r.center.len() != r.scale.len() || r.log1p.len() != r.center.len() => {
            fail("center, scale and log1p")
        }
        Method::Robust(r)
            if r.components
                .iter()
                .map(|c| &***c)
                .chain(r.by_context.values().map(Vec::as_slice))
                .flatten()
                .any(|row| row.len() != r.center.len()) =>
        {
            fail("components and values")
        }
        _ => Ok(()),
    }
}
