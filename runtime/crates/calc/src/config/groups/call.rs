//! A `block` entry of a list-form set: a block of the bundle bound to the
//! set's names (`groups.rs`). The block tells what it reads and gives
//! (`decyra_values::ports::Ports`); each field it reads is the set's name of the
//! same name, each field of its result is assigned to the name of the
//! same name:
//!
//! ```yaml
//! - block: country_groups
//!   with: {country: UPPER(ip_country)}   # a field it reads <- a formula
//!   into: {group_of_ip: group}           # a name of the set <- a result
//!   as: groups                           # the whole result under a name
//! ```
//!
//! With `as`, only the results `into` names are assigned. It expands into
//! the entries one would write by hand: `r: BLOCK("…", RECORD(…))`, then
//! `name: GET(r, "…")` for each result; they count as one written entry.
//! `spread`, `row` and `rows` give a result another shape (`shape.rs`).

use std::collections::BTreeMap;

use decyra_values::ports::Ports;

use super::super::{Bindings, Blocks, Item, fill};
use super::{Frame, Out, assign, target};
use shape::Shapes;

mod shape;

const KEYS: [&str; 4] = ["block", "with", "into", "as"];

pub(super) fn call(
    map: &BTreeMap<String, Item>,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let known = |k: &&String| KEYS.contains(&k.as_str()) || shape::KEYS.contains(&k.as_str());
    if let Some(other) = map.keys().find(|k| !known(k)) {
        return Err(format!(
            "formula set: a `block` entry has `with`, `into`, `as`, `spread`, `row` and `rows`, not '{other}'"
        ));
    }
    let Some(Item::Formula(name)) = map.get("block") else {
        return Err("formula set: `block` names a block of the bundle".into());
    };
    let name = fill(name, bound)?;
    let at = |e: String| format!("formula set: block '{name}': {e}");
    let ports = match out.blocks {
        Blocks::Skip => {
            out.written += 1;
            return Ok(());
        }
        Blocks::Unknown => return Err(at("the blocks of the bundle are not known here".into())),
        Blocks::Known(ask) => ask(&name)?.ok_or_else(|| {
            at("it does not tell what it reads and gives; call it with BLOCK(…)".into())
        })?,
    };
    let whole = match map.get("as") {
        None => None,
        Some(Item::Formula(n)) => Some(fill(n, bound)?),
        Some(_) => return Err(at("`as` is a name".into())),
    };
    let with = names(map.get("with"), "with").map_err(at)?;
    let into = names(map.get("into"), "into").map_err(at)?;
    let input = input(&ports, &with, frame, bound).map_err(at)?;
    if let Some(unknown) = into.values().find(|o| !ports.outputs.contains(*o)) {
        return Err(at(format!("it gives no '{unknown}' (`into`)")));
    }
    let shapes = Shapes::of(map, &ports).map_err(at)?;
    out.written += 1;
    out.held = true;
    let to = (&into, whole.as_deref(), &shapes);
    results((&name, &input), &ports, to, frame, out);
    out.held = false;
    Ok(())
}

/// The entries of the call: the result under its name, then each result
/// field under the set's name for it, then the results in another shape.
fn results(
    (block, input): (&str, &str),
    ports: &Ports,
    (into, whole, shapes): (&BTreeMap<String, String>, Option<&str>, &Shapes<'_>),
    frame: &Frame,
    out: &mut Out<'_>,
) {
    let result = match whole {
        Some(n) => target(n, frame, out),
        None => out.hidden("block"),
    };
    assign(
        result.clone(),
        format!("BLOCK(\"{block}\", {input})"),
        frame,
        out,
    );
    let named: BTreeMap<&String, &String> = into.iter().map(|(n, o)| (o, n)).collect();
    for output in &ports.outputs {
        let to = match (named.get(output), whole) {
            (Some(n), _) => (*n).clone(),
            (None, None) if !shapes.takes(output) => output.clone(),
            (None, _) => continue,
        };
        let to = target(&to, frame, out);
        if let Some(ty) = ports.types.get(output) {
            out.x.derived.insert(to.clone(), ty.clone());
        }
        assign(to, format!("GET({result}, \"{output}\")"), frame, out);
    }
    shapes.entries(&result, ports, frame, out);
}

fn names(item: Option<&Item>, key: &str) -> Result<BTreeMap<String, String>, String> {
    match item {
        None => Ok(BTreeMap::new()),
        Some(Item::Names(map)) => Ok(map.clone()),
        Some(_) => Err(format!("`{key}` is a map of names")),
    }
}

/// The input record: each field the block reads is the set's name of the
/// same name, or the formula `with` gives it (by the field's name, or by
/// its path with dots where two fields share a name).
fn input(
    ports: &Ports,
    with: &BTreeMap<String, String>,
    frame: &Frame,
    bound: &Bindings,
) -> Result<String, String> {
    let mut used = Vec::new();
    let mut cells = Vec::with_capacity(ports.inputs.len());
    for path in &ports.inputs {
        let leaf = path.last().ok_or("a field it reads has no name")?;
        let dotted = path.join(".");
        let written = match (with.get(&dotted), with.get(leaf)) {
            (Some(formula), _) => {
                used.push(dotted.as_str().to_owned());
                formula.clone()
            }
            (None, Some(formula)) => {
                used.push(leaf.clone());
                formula.clone()
            }
            (None, None) => leaf.clone(),
        };
        cells.push((path.as_slice(), frame.text(&written, bound)?));
    }
    if let Some(unknown) = with.keys().find(|k| !used.contains(*k)) {
        return Err(format!("it reads no '{unknown}' (`with`)"));
    }
    Ok(record(&cells))
}

/// `RECORD(…)` of the cells by their paths: a cell with a longer path
/// stands in the record of its first segment.
fn record(cells: &[(&[String], String)]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut seen: Vec<&String> = Vec::new();
    for (path, value) in cells {
        let Some((first, rest)) = path.split_first() else {
            continue;
        };
        if rest.is_empty() {
            parts.push(format!("\"{first}\", {value}"));
        } else if !seen.contains(&first) {
            seen.push(first);
            let inner: Vec<(&[String], String)> = (cells.iter())
                .filter(|(p, _)| p.len() > 1 && &p[0] == first)
                .map(|(p, v)| (&p[1..], v.clone()))
                .collect();
            parts.push(format!("\"{first}\", {}", record(&inner)));
        }
    }
    format!("RECORD({})", parts.join(", "))
}

#[cfg(test)]
mod tests;
