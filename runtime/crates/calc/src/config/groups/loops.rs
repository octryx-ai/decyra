//! `loop` entries of a list-form set: its entries run once per pass, over
//! `times` passes, the rows of a matrix or list (`rows`, the row read as
//! `row.Column`) or the items of a list (`over`, each `as` a name).
//! `skip: <condition>` ends the pass, `stop: <condition>` the loop; both at
//! their place, also inside `if`, and an inner loop's only that loop.
//!
//! Every name the loop assigns is a name of the set: it starts with its
//! value before the loop (its type's default, blank when untyped, if
//! nothing assigned it yet), is carried from pass to pass and keeps its
//! last value after the loop. The loop expands into the form one would
//! write by hand — a `REDUCE` over the passes whose `LAMBDA` binds the
//! names with `LET`, then `name: GET(loop__1, "name")` — with hidden names
//! (`acc__1`, `it__1`, `go__1`, `cont__1`, `brk__1`) that never stand in
//! the file. A typed name is stored as its type on every assignment in the
//! loop too (`crate::loops`).

use std::collections::BTreeSet;

use super::super::{Bindings, Loop};
use super::{Frame, Out, assign, is_reserved, items, target};
use crate::set::Entry;

/// The hidden names of one loop.
#[derive(Clone)]
pub(in crate::config) struct Ids {
    acc: String,
    item: String,
    go: String,
    cont: String,
    brk: String,
}

pub(super) fn expand(
    def: &Loop,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let name = out.hidden("loop");
    let n = name.trim_start_matches("loop__").to_owned();
    let id = |kind: &str| format!("{kind}__{n}");
    let ids = Ids {
        acc: id("acc"),
        item: id("it"),
        go: id("go"),
        cont: id("cont"),
        brk: id("brk"),
    };
    let (list, row) = head(def, frame, bound)?;
    let mut inner = frame.clone();
    inner.cond = None;
    inner.alive.clear();
    inner.looping = Some(ids.clone());
    if let (Some(_), Some(alias)) = (&def.over, &def.name) {
        inner.rename.insert(alias.clone(), ids.item.clone());
    }
    let known = out.known.clone();
    let held = out.held;
    let body = body(def, &inner, &ids, bound, out)?;
    let body = match &row {
        Some((alias, rows)) => rows_read(body, alias, rows, &ids.item)?,
        None => body,
    };
    let carried = carried(&body);
    assign(
        name.clone(),
        reduce(&ids, &list, &body, (&carried, &known))?,
        frame,
        out,
    );
    out.held = true;
    for c in &carried {
        assign(c.clone(), format!("GET({name}, \"{c}\")"), frame, out);
    }
    out.held = held;
    Ok(())
}

/// The body's entries as the set would have them, kept apart from the set's.
fn body(
    def: &Loop,
    inner: &Frame,
    ids: &Ids,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<Vec<Entry>, String> {
    let (saved, origins, held) = (
        std::mem::take(&mut out.x.entries),
        std::mem::take(&mut out.x.origins),
        out.held,
    );
    out.held = true;
    if let Some(index) = &def.index {
        let index = target(index, inner, out);
        out.push(index, ids.item.clone());
    }
    let ran = items(&def.set, inner, bound, out);
    let body = std::mem::replace(&mut out.x.entries, saved);
    out.x.origins = origins;
    out.held = held;
    ran.map(|()| body)
}

/// The passes (a list for `REDUCE`) and, for `rows`, the row's name and rows.
fn head(
    def: &Loop,
    frame: &Frame,
    bound: &Bindings,
) -> Result<(String, Option<(String, String)>), String> {
    let text = |t: &String| frame.text(t, bound);
    match (&def.times, &def.rows, &def.over) {
        (Some(times), None, None) => Ok((format!("SEQUENCE({})", text(times)?), None)),
        (None, Some(rows), None) => {
            let rows = text(rows)?;
            let alias = def.name.clone().unwrap_or_else(|| "row".into());
            Ok((
                format!("SEQUENCE(RECORD_COUNT({rows}))"),
                Some((alias, rows)),
            ))
        }
        (None, None, Some(over)) if def.name.is_some() && def.index.is_none() => {
            Ok((text(over)?, None))
        }
        (None, None, Some(_)) => {
            Err("formula set: a `loop` with `over` names its item (`as`) and has no `index`".into())
        }
        _ => Err("formula set: a `loop` has one of `times`, `rows` and `over`".into()),
    }
}

/// The names the body assigns that are names of the set, in order.
fn carried(body: &[Entry]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    (body.iter())
        .filter_map(|e| match e {
            Entry::Assign { name, .. } if !hidden(name) && seen.insert(name.clone()) => {
                Some(name.clone())
            }
            _ => None,
        })
        .collect()
}

/// A name of the expansion, no name of the set.
fn hidden(name: &str) -> bool {
    is_reserved(name)
        || ["acc__", "it__", "go__", "cont__", "brk__"]
            .iter()
            .any(|k| {
                name.strip_prefix(k)
                    .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            })
}

/// `REDUCE(start, passes, LAMBDA(acc, it, LET(…, RECORD(…))), LAMBDA(acc, acc.brk))`.
fn reduce(
    ids: &Ids,
    list: &str,
    body: &[Entry],
    (carried, known): (&[String], &BTreeSet<String>),
) -> Result<String, String> {
    let Ids {
        acc,
        item,
        go,
        cont,
        brk,
    } = ids;
    let start = fields(carried, (brk, "FALSE"), |c| {
        if known.contains(c) {
            c.to_owned()
        } else {
            format!("INITIAL__(\"{c}\")")
        }
    });
    let mut lets: Vec<String> = carried.iter().map(|c| format!("{c}, {acc}.{c}")).collect();
    lets.extend([
        format!("{cont}, FALSE"),
        format!("{brk}, FALSE"),
        format!("{go}, TRUE"),
    ]);
    start_hidden(body, [go, cont, brk], &mut lets);
    for entry in body {
        let Entry::Assign { name, formula } = entry else {
            return Err(
                "formula set: `stopIf` ends the whole set; in a `loop` write `stop`".into(),
            );
        };
        lets.push(if hidden(name) {
            format!("{name}, {formula}")
        } else {
            format!("{name}, IF({go}, TYPED__(\"{name}\", {formula}), {name})")
        });
    }
    let end = fields(carried, (brk, brk), str::to_owned);
    Ok(format!(
        "REDUCE(RECORD({}), {list}, LAMBDA({acc}, {item}, LET({}, RECORD({}))), LAMBDA({acc}, {acc}.{brk}))",
        start.join(", "),
        lets.join(", "),
        end.join(", ")
    ))
}

/// The body's hidden names (an inner loop's, a group's condition) start
/// blank: one assigned under a condition keeps its value, read in the body.
fn start_hidden(body: &[Entry], own: [&String; 3], lets: &mut Vec<String>) {
    let mut started = BTreeSet::new();
    for entry in body {
        if let Entry::Assign { name, .. } = entry
            && hidden(name)
            && !own.contains(&name)
            && started.insert(name.clone())
        {
            lets.push(format!("{name}, BLANK()"));
        }
    }
}

/// `"name", value` for each carried name, then the loop's `brk` flag.
fn fields(
    carried: &[String],
    (brk, flag): (&str, &str),
    value: impl Fn(&str) -> String,
) -> Vec<String> {
    (carried.iter())
        .map(|c| format!("\"{c}\", {}", value(c)))
        .chain([format!("\"{brk}\", {flag}")])
        .collect()
}

/// `skip: <condition>` or `stop: <condition>` inside a loop.
pub(super) fn control(
    key: &str,
    written: &str,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let Some(Ids { go, cont, brk, .. }) = frame.looping.clone() else {
        return Err(format!("formula set: `{key}` belongs in a `loop`"));
    };
    let cond = frame.text(written, bound)?;
    let cond = match frame.guard() {
        Some(g) => format!("AND({g}, {cond})"),
        None => cond,
    };
    let flag = if key == "skip" { &cont } else { &brk };
    out.push(flag.clone(), format!("OR({flag}, AND({go}, {cond}))"));
    out.push(go, format!("NOT(OR({cont}, {brk}))"));
    Ok(())
}

/// `row.Column` in the body's formulas: that column of the pass's row.
fn rows_read(body: Vec<Entry>, alias: &str, rows: &str, item: &str) -> Result<Vec<Entry>, String> {
    body.into_iter()
        .map(|e| match e {
            Entry::Assign { name, formula } => Ok(Entry::Assign {
                name,
                formula: columns(&formula, alias, rows, item)?,
            }),
            other @ Entry::StopIf(_) => Ok(other),
        })
        .collect()
}

/// `formula` with each `alias.Column` as `VALUE(rows, "Column", item)`.
fn columns(formula: &str, alias: &str, rows: &str, item: &str) -> Result<String, String> {
    let Ok(expr) = crate::parser::parse(formula) else {
        return Ok(formula.to_owned());
    };
    let mut at: Vec<usize> = (crate::names::free_at(&expr).into_iter())
        .filter(|(name, _)| name == alias)
        .map(|(_, col)| col - 1)
        .collect();
    at.sort_unstable_by(|a, b| b.cmp(a));
    let mut chars: Vec<char> = formula.chars().collect();
    for start in at {
        let dot = start + alias.chars().count();
        let end = (dot + 1..chars.len())
            .find(|&i| !(chars[i].is_alphanumeric() || chars[i] == '_'))
            .unwrap_or(chars.len());
        if chars.get(dot) != Some(&'.') || end == dot + 1 {
            return Err(format!(
                "formula set: a loop's `{alias}` is read by its columns: `{alias}.Column`"
            ));
        }
        let column: String = chars[dot + 1..end].iter().collect();
        let value = format!("VALUE({rows}, \"{column}\", {item})");
        chars.splice(start..end, value.chars());
    }
    Ok(chars.into_iter().collect())
}
