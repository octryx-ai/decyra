//! `if` groups and `scope`s of a list-form set (groups.rs).

use std::collections::{BTreeMap, BTreeSet};

use super::super::{Bindings, Item, Scope, SetDef};
use super::{Frame, Out, items};

/// `if` with `then`, maybe `elif` cases and `else`: every condition once,
/// before any branch runs, each only when no earlier one held (`elif` case
/// k is `IF(earlier, FALSE, c_k)`); then the entries of the branch that
/// holds.
pub(super) fn group(
    map: &BTreeMap<String, Item>,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    if let Some(other) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "if" | "then" | "elif" | "else"))
    {
        return Err(format!(
            "formula set: an `if` entry has `then`, `elif` and `else`, not '{other}'"
        ));
    }
    let Some(Item::Formula(written)) = map.get("if") else {
        return Err("formula set: `then`, `elif` and `else` need `if: condition`".into());
    };
    let cases = cases(map.get("elif"))?;
    let conds: Vec<&String> = std::iter::once(written)
        .chain(cases.iter().map(|c| c.0))
        .collect();
    let (mut held, no) = conditions(&conds, map.contains_key("else"), frame, bound, out)?;
    let yes = held.remove(0);
    branch("then", map.get("then"), Some(yes), frame, bound, out)?;
    for ((_, entries), name) in cases.iter().zip(held) {
        branch("elif", Some(*entries), Some(name), frame, bound, out)?;
    }
    branch("else", map.get("else"), no, frame, bound, out)
}

/// The hidden names of the conditions (`if`, then each `elif` case: true
/// only when no earlier one held) and of `else` (none held), all under the
/// frame's guard.
fn conditions(
    conds: &[&String],
    otherwise: bool,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(Vec<String>, Option<String>), String> {
    let g = frame.guard();
    let within = |value: String| match &g {
        Some(g) => format!("IF({g}, {value}, FALSE)"),
        None => value,
    };
    let mut taken: Vec<String> = Vec::with_capacity(conds.len());
    for written in conds {
        let test = format!("IF({}, TRUE, FALSE)", frame.text(written, bound)?);
        let name = out.hidden("if");
        let value = if taken.is_empty() {
            test
        } else {
            format!("IF({}, FALSE, {test})", any(&taken))
        };
        out.push(name.clone(), within(value));
        taken.push(name);
    }
    let no = otherwise.then(|| {
        let no = out.hidden("else");
        out.push(no.clone(), within(format!("NOT({})", any(&taken))));
        no
    });
    Ok((taken, no))
}

/// `OR` of the names, or the one name.
fn any(names: &[String]) -> String {
    match names {
        [one] => one.clone(),
        many => format!("OR({})", many.join(", ")),
    }
}

/// The `elif` cases: a list of `condition: [entries]`.
fn cases(item: Option<&Item>) -> Result<Vec<(&String, &Item)>, String> {
    let list = match item {
        None => return Ok(Vec::new()),
        Some(Item::Entries(list)) => list,
        Some(Item::Templates(list)) if list.is_empty() => return Ok(Vec::new()),
        Some(_) => return Err(ELIF.into()),
    };
    list.iter()
        .map(|case| {
            let mut one = case.iter();
            match (one.next(), one.next()) {
                (Some((cond, entries @ Item::Entries(_))), None) => Ok((cond, entries)),
                (Some((cond, entries @ Item::Templates(t))), None) if t.is_empty() => {
                    Ok((cond, entries))
                }
                _ => Err(ELIF.into()),
            }
        })
        .collect()
}

const ELIF: &str = "formula set: `elif` is a list of `condition: [entries]`";

/// The entries of a branch, under its condition.
fn branch(
    key: &str,
    item: Option<&Item>,
    cond: Option<String>,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let (Some(cond), Some(item)) = (cond, item) else {
        return Ok(());
    };
    let inner = Frame {
        cond: Some(cond),
        ..frame.clone()
    };
    match item {
        Item::Entries(list) => items(list, &inner, bound, out),
        Item::Templates(list) if list.is_empty() => Ok(()),
        _ => Err(format!("formula set: `{key}` is a list of entries")),
    }
}

pub(super) fn scope(
    scope: &Scope,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let name = scope_name(scope)?;
    let mut inner = frame.clone();
    let auto = super::auto::decide(scope, out);
    let locals: BTreeSet<&String> = (scope.types.keys())
        .chain(scope.local.iter().filter(|n| *n != "auto"))
        .chain(&auto)
        .collect();
    for local in locals {
        let to = format!("{local}_{name}");
        if !out.x.hidden.insert(to.clone()) {
            return Err(format!(
                "formula set: scope '{name}': '{to}' is a local name twice"
            ));
        }
        out.x.locals.insert(to.clone(), local.clone());
        inner.rename.insert(local.clone(), to);
    }
    for (from, to) in &scope.bind {
        if inner
            .rename
            .get(from)
            .is_some_and(|r| r.ends_with(&format!("_{name}")))
        {
            return Err(format!(
                "formula set: scope '{name}': '{from}' is a local name and bound"
            ));
        }
        let target = frame.rename.get(to).cloned().unwrap_or_else(|| to.clone());
        inner.rename.insert(from.clone(), target);
    }
    for (local, def) in &scope.types {
        out.x.types.insert(format!("{local}_{name}"), def.clone());
    }
    if exits(&scope.set) {
        let alive = out.hidden("alive");
        out.push(alive.clone(), "TRUE".into());
        inner.alive.push(alive.clone());
        inner.exit = Some(alive);
    }
    items(&scope.set, &inner, bound, out)
}

/// Whether the entries have an `exitIf` of their own scope (not of a scope
/// inside).
fn exits(list: &[BTreeMap<String, Item>]) -> bool {
    list.iter().any(|map| {
        map.iter().any(|(key, item)| match (key.as_str(), item) {
            ("exitIf", _) => true,
            ("then" | "else", Item::Entries(inner)) => exits(inner),
            ("elif", Item::Entries(cases)) => cases.iter().any(|case| {
                case.values()
                    .any(|e| matches!(e, Item::Entries(inner) if exits(inner)))
            }),
            ("each", Item::Each(each)) => set_exits(&each.set),
            ("each", Item::Templates(all)) => all.iter().any(|e| set_exits(&e.set)),
            _ => false,
        })
    })
}

fn set_exits(set: &SetDef) -> bool {
    matches!(set, SetDef::List(list) if exits(list))
}

/// A scope's name: letters, digits and `_`.
fn scope_name(scope: &Scope) -> Result<&String, String> {
    let name = &scope.name;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!(
            "formula set: scope '{name}': a name of letters, digits and '_'"
        ));
    }
    Ok(name)
}
