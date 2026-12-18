//! The names a scope's entries assign, for `local: auto` (`auto.rs`), and
//! the written form of `local`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;

use super::super::super::{Bindings, Each, Item, Rows, SetDef, fill};
use super::KEYS;

pub(super) fn assigned_in(
    list: &[BTreeMap<String, Item>],
    bound: &Bindings,
    out: &mut BTreeSet<String>,
) {
    for map in list {
        if map.contains_key("block") {
            block_assigns(map, out);
            continue;
        }
        for (key, item) in map {
            match item {
                Item::Cases(_)
                | Item::Formula(_)
                | Item::Number(_)
                | Item::Bool(_)
                | Item::Names(_)
                    if !KEYS.contains(&key.as_str()) =>
                {
                    let key = fill(key, bound).unwrap_or_else(|_| key.clone());
                    if is_name(&key) {
                        out.insert(key);
                    }
                }
                Item::Entries(list) => assigned_in(list, bound, out),
                Item::Loop(l) => assigned_in(&l.set, bound, out),
                Item::Each(each) => each_assigns(each, bound, out),
                Item::Templates(list) => {
                    for each in list {
                        each_assigns(each, bound, out);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The names an `each` with rows written in place builds.
fn each_assigns(each: &Each, bound: &Bindings, out: &mut BTreeSet<String>) {
    let (Rows::List(rows), SetDef::List(list)) = (&each.rows, each.set.as_ref()) else {
        return;
    };
    for row in rows {
        let mut inner = bound.to_vec();
        inner.push((each.var.clone(), row.clone()));
        assigned_in(list, &inner, out);
    }
}

/// The set names a block entry assigns: `as`, the keys of `into` and
/// `row`, the names of `rows`.
fn block_assigns(map: &BTreeMap<String, Item>, out: &mut BTreeSet<String>) {
    for (key, item) in map {
        match (key.as_str(), item) {
            ("as", Item::Formula(name)) if is_name(name) => {
                out.insert(name.clone());
            }
            ("into" | "row", Item::Names(names)) => {
                out.extend(names.keys().filter(|n| is_name(n)).cloned());
            }
            ("rows", Item::Rows(rows)) => out.extend(rows.keys().filter(|n| is_name(n)).cloned()),
            _ => {}
        }
    }
}

fn is_name(key: &str) -> bool {
    key.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `local: auto`, `local: [names]` or `local: [auto, names]`: the names,
/// with `auto` as one of them.
pub(in crate::config) fn written<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<String>, D::Error> {
    match serde_json::Value::deserialize(d)? {
        Value::String(s) if s == "auto" => Ok(vec![s]),
        Value::Array(items) => items
            .into_iter()
            .map(|v| match v {
                Value::String(s) => Ok(s),
                other => Err(serde::de::Error::custom(format!(
                    "local: a name, found {other}"
                ))),
            })
            .collect(),
        other => Err(serde::de::Error::custom(format!(
            "local: `auto` or a list of names, found {other}"
        ))),
    }
}
