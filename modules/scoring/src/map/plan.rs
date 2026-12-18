//! The field operations of a `map` step, checked and built once at load
//! time, and the reading of maps and map tables at run time.

use std::collections::{BTreeMap, BTreeSet};

use decyra_sdk::{CompileCx, Eval, Table, Template};
use rhai::Dynamic;
use serde_json::{Map, Value};

/// The operations as written in the step.
pub(crate) struct Written<'a> {
    pub keep: Option<&'a [String]>,
    pub set: &'a Map<String, Value>,
    pub rename: &'a BTreeMap<String, String>,
    pub rename_all: Option<&'a super::rename_all::RenameAllConfig>,
    pub copy: &'a BTreeMap<String, String>,
    pub drop: &'a [String],
    pub drop_empty: bool,
    pub default: &'a Map<String, Value>,
}

/// A value of `set` or `default`.
enum Fill {
    /// A literal, built once.
    Fixed(Dynamic),
    Template(Template),
}

/// A field name (Rhai's own key type is not public; short names convert
/// without allocating).
type Identifier = String;

pub(crate) struct Ops {
    keep: Option<BTreeSet<Identifier>>,
    copy: Vec<(Identifier, Identifier)>,
    rename: Vec<(Identifier, Identifier)>,
    rename_all: Option<super::rename_all::RenameAll>,
    set: Vec<(Identifier, Fill)>,
    default: Vec<(Identifier, Fill)>,
    drop: Vec<Identifier>,
    drop_empty: bool,
}

impl Ops {
    pub fn compile(w: &Written<'_>, cx: &mut CompileCx<'_>) -> Result<Self, String> {
        let keep = (w.keep.iter())
            .map(|fields| fields.iter().map(|f| field("keep", f)).collect())
            .next()
            .transpose()?;
        Ok(Self {
            keep,
            copy: pairs("copy", w.copy)?,
            rename: pairs("rename", w.rename)?,
            rename_all: w
                .rename_all
                .map(super::rename_all::RenameAll::compile)
                .transpose()?,
            set: fills("set", w.set, cx)?,
            default: fills("default", w.default, cx)?,
            drop: (w.drop.iter())
                .map(|f| field("drop", f))
                .collect::<Result<_, _>>()?,
            drop_empty: w.drop_empty,
        })
    }

    /// keep → copy → rename → renameAll → set → default → drop → dropEmpty
    /// on `map`.
    pub fn apply(&self, map: &mut rhai::Map, ev: &mut Eval<'_>) -> Result<(), String> {
        if let Some(keep) = &self.keep {
            map.retain(|name, _| keep.contains(name.as_str()));
        }
        let copied: Vec<(&str, Dynamic)> = (self.copy.iter())
            .filter_map(|(from, to)| Some((to.as_str(), map.get(from.as_str())?.clone())))
            .collect();
        map.extend(copied.into_iter().map(|(to, v)| (to.into(), v)));
        let moved: Vec<(&str, Dynamic)> = (self.rename.iter())
            .filter_map(|(from, to)| Some((to.as_str(), map.remove(from.as_str())?)))
            .collect();
        map.extend(moved.into_iter().map(|(to, v)| (to.into(), v)));
        if let Some(rename_all) = &self.rename_all {
            rename_all.apply(map)?;
        }
        for (name, fill) in &self.set {
            let value = fill.value(ev).map_err(|e| format!("set '{name}': {e}"))?;
            map.insert(name.as_str().into(), value);
        }
        for (name, fill) in &self.default {
            if map.get(name.as_str()).is_none_or(Dynamic::is_unit) {
                let value = fill
                    .value(ev)
                    .map_err(|e| format!("default '{name}': {e}"))?;
                map.insert(name.as_str().into(), value);
            }
        }
        for name in &self.drop {
            map.remove(name.as_str());
        }
        if self.drop_empty {
            map.retain(|_, v| {
                v.read_lock::<rhai::ImmutableString>()
                    .is_none_or(|t| !t.is_empty())
            });
        }
        Ok(())
    }
}

impl Fill {
    fn value(&self, ev: &mut Eval<'_>) -> Result<Dynamic, String> {
        match self {
            Self::Fixed(value) => Ok(value.clone()),
            Self::Template(template) => ev.value(template),
        }
    }
}

fn field(op: &str, name: &str) -> Result<Identifier, String> {
    if name.is_empty() {
        return Err(format!("{op}: a field name is empty"));
    }
    Ok(name.into())
}

/// `{source: target}`; two sources may not write the same target.
fn pairs(
    op: &str,
    written: &BTreeMap<String, String>,
) -> Result<Vec<(Identifier, Identifier)>, String> {
    let mut targets: BTreeMap<&str, &str> = BTreeMap::new();
    for (from, to) in written {
        if let Some(other) = targets.insert(to, from) {
            return Err(format!("{op}: '{other}' and '{from}' both become '{to}'"));
        }
    }
    (written.iter())
        .map(|(from, to)| Ok((field(op, from)?, field(op, to)?)))
        .collect()
}

fn fills(
    op: &str,
    written: &Map<String, Value>,
    cx: &mut CompileCx<'_>,
) -> Result<Vec<(Identifier, Fill)>, String> {
    (written.iter())
        .map(|(name, value)| {
            let mut sources = Vec::new();
            Template::sources(value, &mut sources);
            let fill = if sources.is_empty() {
                Fill::Fixed(Table::of(value))
            } else {
                Fill::Template(
                    cx.template(value)
                        .map_err(|e| format!("{op} '{name}': {e}"))?,
                )
            };
            Ok((field(op, name)?, fill))
        })
        .collect()
}

/// A map or map table as a Rhai map; otherwise what was found instead.
pub(crate) fn into_map(value: Dynamic) -> Result<rhai::Map, String> {
    if value.is_map() {
        let found = kind(&value);
        return value.try_cast::<rhai::Map>().ok_or(found);
    }
    decyra_sdk::as_map(&value).ok_or_else(|| kind(&value))
}

/// What a `null` field of a merged map does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nulls {
    /// Writes `null` (default).
    Write,
    /// Removes the field (`nullRemoves`).
    Remove,
    /// Leaves the field as it is (`nullSkips`).
    Skip,
}

/// Lays `value` over `map`: a map, a list of maps in order, or `()` (a
/// skipped step) which adds nothing; a `()` field as `nulls` says.
pub(crate) fn merge(map: &mut rhai::Map, value: Dynamic, nulls: Nulls) -> Result<(), String> {
    let items = if value.is_array() {
        value.try_cast::<rhai::Array>().unwrap_or_default()
    } else if let Some(items) = (!value.is_map())
        .then(|| decyra_sdk::as_array(&value))
        .flatten()
    {
        items
    } else {
        return layer(map, value, nulls)
            .map_err(|found| format!("merge is not a map, found {found}"));
    };
    for (i, item) in items.into_iter().enumerate() {
        layer(map, item, nulls)
            .map_err(|found| format!("merge[{i}] is not a map, found {found}"))?;
    }
    Ok(())
}

fn layer(map: &mut rhai::Map, value: Dynamic, nulls: Nulls) -> Result<(), String> {
    if value.is_unit() {
        return Ok(());
    }
    for (name, field) in into_map(value)? {
        match (field.is_unit(), nulls) {
            (true, Nulls::Remove) => {
                map.remove(&name);
            }
            (true, Nulls::Skip) => {}
            _ => {
                map.insert(name, field);
            }
        }
    }
    Ok(())
}

/// What a value is, for messages.
fn kind(value: &Dynamic) -> String {
    let named = if value.is_unit() {
        "()"
    } else if value.is_array() || decyra_sdk::as_array(value).is_some() {
        "a list"
    } else if value.is_string() {
        "a text"
    } else if value.is_int() || value.is_float() {
        "a number"
    } else if value.is_bool() {
        "a boolean"
    } else {
        return value.type_name().to_owned();
    };
    named.to_owned()
}
