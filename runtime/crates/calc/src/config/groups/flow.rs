//! `stopIf`, `exitIf` and `each` of a list-form set (groups.rs).

use super::super::{Bindings, Each, Item, Rows, rows_of};
use super::{Frame, Out, def};
use crate::set::Entry;

/// `stopIf` inside a group stops only when the group runs.
pub(super) fn stop(
    written: &str,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let cond = frame.text(written, bound)?;
    let cond = match frame.guard() {
        Some(g) => format!("IF({g}, {cond}, FALSE)"),
        None => cond,
    };
    out.record(Entry::StopIf(cond));
    Ok(())
}

/// `exitIf`: the scope's `alive` name turns false; its later entries skip.
pub(super) fn exit(
    written: &str,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let Some(alive) = frame.exit.clone() else {
        return Err("formula set: `exitIf` belongs in a `scope`".into());
    };
    let cond = frame.text(written, bound)?;
    let g = frame.guard().unwrap_or_else(|| "TRUE".into());
    out.push(
        alive.clone(),
        format!("IF({g}, IF({cond}, FALSE, {alive}), {alive})"),
    );
    Ok(())
}

pub(super) fn repeat(
    each: &Each,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    let rows = match &each.rows {
        Rows::List(rows) => rows.clone(),
        Rows::File(reference) => rows_of(reference, out.files)?,
        Rows::Map(map) => super::super::map_rows(map),
    };
    for row in rows {
        let mut inner = bound.to_vec();
        inner.push((each.var.clone(), row));
        def(&each.set, frame, &inner, out)?;
    }
    Ok(())
}

/// The formula of a constant entry: a number, `TRUE`/`FALSE`, or a text
/// written `{text: "…"}`.
pub(super) fn constant(item: &Item, bound: &Bindings) -> Option<String> {
    match item {
        Item::Number(n) => Some(n.to_string()),
        Item::Bool(b) => Some(if *b { "TRUE" } else { "FALSE" }.into()),
        Item::Names(map) if map.len() == 1 => {
            // An `each` fills its templates in a text constant too.
            let text = map.get("text")?;
            let text = super::super::fill(text, bound).unwrap_or_else(|_| text.clone());
            Some(format!("\"{}\"", text.replace('"', "\"\"")))
        }
        _ => None,
    }
}
