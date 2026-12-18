//! `REDUCE` whose state is a record literal, `RECORD("a", …, "b", …)`, and
//! whose lambda gives a record literal with the same fields (at the end
//! of a `LET` chain): each field is a Rhai local across the iterations.
//! `acc.a` reads the local, the next state is a few assignments, and the
//! record is built once, after the loop. A body that reads the state as a
//! whole falls back to the record state (`super::fold`).

use std::fmt::Write as _;

use super::shape::{let_args, names_of, pairs, record, tail};
use super::{Built, LOOP, lambda};
use crate::bindings::name_of;
use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{BLOCK, Code, Field, Translator, string};

/// The state fields as locals.
type Fields = Vec<Field>;

/// The fold with the state as locals, or `None` when the state is not
/// a record literal in and out, or is read as a whole.
pub(super) fn reduce(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Option<Built> {
    let initial = pairs(&args[0])?;
    let (names, body) = lambda(&args[2], 2, "REDUCE").ok()?;
    let next = pairs(tail(body)?)?;
    if names_of(&initial) != names_of(&next) {
        return None;
    }
    match locals(cx, args, col, &initial, &names, body) {
        Ok(Some(code)) => Some(Ok(code)),
        Ok(None) => None,
        Err(e) => Some(Err(e)),
    }
}

fn locals(
    cx: &mut Translator<'_>,
    args: &[Expr],
    col: usize,
    initial: &[(&str, &Expr)],
    names: &[&Expr],
    body: &Expr,
) -> Result<Option<Code>, Error> {
    let starts = (initial.iter())
        .map(|(_, e)| cx.expr(e))
        .collect::<Result<Vec<_>, _>>()?;
    let items = cx.expr(&args[1])?;
    let mut fields = fields_of(cx, initial, &starts);
    let (x, next, depth, whole) = match typed(cx, names, body, &mut fields) {
        Some(found) => found,
        None => untyped(cx, names, body, &mut fields)?,
    };
    let stop = args.get(3).map(|s| stopper(cx, s, &fields)).transpose()?;
    if whole || stop.as_ref().is_some_and(|s| s.1) {
        return Ok(None);
    }
    let loop_ = Loop {
        x,
        items: &items,
        next,
        stop: stop.as_ref().map(|s| &s.0),
    };
    let inner = (starts.iter().chain([&items]))
        .map(|c| c.depth)
        .chain([depth, stop.as_ref().map_or(0, |s| s.0.depth)])
        .max()
        .unwrap_or(0);
    Code::new(
        emit(&fields, &starts, &loop_),
        Ty::Any,
        col,
        inner + LOOP + BLOCK,
    )
    .map(Some)
}

/// One translation of the body: the loop name, the body, its depth and
/// whether it reads the state as a whole.
type Pass = (String, String, usize, bool);

/// Translations of the body at most, while the field types settle.
const PASSES: usize = 3;

/// The body with each field typed as its start value: a field one of
/// whose new values has another type loses its type, and the body is
/// translated again, until no field loses one. Then every iteration keeps
/// the types (induction): `IF(c, x, acc.n)` keeps `n` a number. `None`
/// when a pass fails (a type check only these types see), no field is
/// typed, or the types do not settle; `fields` gets the types.
fn typed(
    cx: &mut Translator<'_>,
    names: &[&Expr],
    body: &Expr,
    fields: &mut Fields,
) -> Option<Pass> {
    let mut held = fields.clone();
    for _ in 0..PASSES {
        if held.iter().all(|f| f.ty == Ty::Any && !f.float) {
            return None;
        }
        let mut out = held.clone();
        let found = pass(cx, names, body, &held, &mut out).ok()?;
        let settled = (held.iter().zip(&out)).all(|(a, b)| a.ty == b.ty && a.float == b.float);
        if settled || found.3 {
            *fields = held;
            return Some(found);
        }
        held = out;
    }
    None
}

/// The body with the fields untyped; then once more with the types of
/// fields whose start and every new value agree on one.
fn untyped(
    cx: &mut Translator<'_>,
    names: &[&Expr],
    body: &Expr,
    fields: &mut Fields,
) -> Result<Pass, Error> {
    let found = pass(cx, names, body, &unknown(fields), fields)?;
    if found.3 || fields.iter().all(|f| f.ty == Ty::Any) {
        return Ok(found);
    }
    let (x, next, depth, _) = pass(cx, names, body, fields, &mut fields.clone())?;
    Ok((x, next, depth, false))
}

/// One translation of the body with the state held as `held` (`Pass`).
/// `fields` gets the types the new values have.
fn pass(
    cx: &mut Translator<'_>,
    names: &[&Expr],
    body: &Expr,
    held: &Fields,
    fields: &mut Fields,
) -> Result<Pass, Error> {
    let mark = cx.mark();
    cx.bind(name_of(names[0], "LAMBDA")?, names[0].col)?;
    let acc = cx.hold_fields(held);
    let next = (cx.bind(name_of(names[1], "LAMBDA")?, names[1].col))
        .and_then(|x| statements(cx, body, fields).map(|s| (x, s)));
    let whole = cx.read_whole(acc);
    cx.unbind(mark);
    let (x, (next, depth)) = next?;
    Ok((x, next, depth, whole))
}

/// A local per field, typed as its start value.
fn fields_of(cx: &mut Translator<'_>, initial: &[(&str, &Expr)], starts: &[Code]) -> Fields {
    (initial.iter().zip(starts))
        .map(|((name, _), start)| Field {
            name: (*name).to_owned(),
            var: cx.temp(),
            ty: start.ty,
            float: start.float,
        })
        .collect()
}

/// The translated parts of the loop.
struct Loop<'c> {
    x: String,
    items: &'c Code,
    next: String,
    stop: Option<&'c Code>,
}

/// `{ let t_1 = …; for x in formula_items(…) { …; if stop { break; } } #{"a": t_1} }`.
fn emit(fields: &Fields, starts: &[Code], l: &Loop<'_>) -> String {
    let mut rhai = String::from("{ ");
    for (field, start) in fields.iter().zip(starts) {
        let _ = write!(rhai, "let {} = {}; ", field.var, start.rhai);
    }
    let _ = write!(
        rhai,
        "for {} in formula_items({}) {{ {}",
        l.x, l.items.rhai, l.next
    );
    if let Some(stop) = l.stop {
        let _ = write!(rhai, "if {} {{ break; }} ", stop.rhai);
    }
    let out: Vec<String> = (fields.iter())
        .map(|f| format!("{}: {}", string(&f.name), f.var))
        .collect();
    let _ = write!(rhai, "}} #{{{}}} }}", out.join(", "));
    rhai
}

/// The loop body: the `LET` names as `let`, then the next state as
/// assignments to the field locals; and its depth.
fn statements(
    cx: &mut Translator<'_>,
    e: &Expr,
    fields: &mut Fields,
) -> Result<(String, usize), Error> {
    let Some(args) = let_args(e) else {
        return assignments(cx, e, fields);
    };
    let mut out = String::new();
    let mut depth = 0;
    for pair in args[..args.len() - 1].chunks(2) {
        let name = name_of(&pair[0], "LET")?;
        let value = cx.expr(&pair[1])?;
        let mark = cx.mark();
        let var = cx.bind(name, pair[0].col)?;
        // A `LET` name is never assigned again: it has its value's type,
        // so `NOT(brk)` on `brk, FALSE` is Rhai's `!`.
        cx.declare(name, value.ty, value.float);
        depth = depth.max(value.depth);
        // `LET(x, acc.x, …)` names the field local itself: no copy. Field
        // locals change only after the body, so the name keeps its value.
        if fields.iter().any(|f| f.var == value.rhai) {
            cx.unbind(mark);
            cx.alias(name, &value.rhai);
            cx.declare(name, value.ty, value.float);
            continue;
        }
        let _ = write!(out, "let {var} = {}; ", value.rhai);
    }
    let (rest, inner) = statements(cx, &args[args.len() - 1], fields)?;
    out.push_str(&rest);
    Ok((out, depth.max(inner)))
}

/// `RECORD("a", x, …)` as assignments of the field locals. A value that
/// may read a field local is computed into a temporary first, so every
/// value sees the state before the iteration. A field keeps its static
/// type only when every value it gets has it.
fn assignments(
    cx: &mut Translator<'_>,
    e: &Expr,
    fields: &mut Fields,
) -> Result<(String, usize), Error> {
    let args = record(e).ok_or_else(|| Error::new(e.col, "REDUCE needs a RECORD here"))?;
    let (mut temps, mut sets, mut depth) = (String::new(), String::new(), 0);
    for pair in args.chunks(2) {
        let Kind::Text(name) = &pair[0].kind else {
            return Err(Error::new(pair[0].col, "RECORD needs a text name"));
        };
        let at = (fields.iter().position(|f| f.name == *name))
            .ok_or_else(|| Error::new(pair[0].col, "REDUCE: the state changes its fields"))?;
        let value = cx.expr(&pair[1])?;
        depth = depth.max(value.depth);
        let field = &mut fields[at];
        if value.rhai == field.var {
            continue;
        }
        if value.ty != field.ty {
            field.ty = Ty::Any;
        }
        field.float &= value.float;
        let var = field.var.clone();
        if reads_no_state(&pair[1], &value, fields) {
            let _ = write!(sets, "{var} = {}; ", value.rhai);
        } else {
            let t = cx.temp();
            let _ = write!(temps, "let {t} = {}; ", value.rhai);
            let _ = write!(sets, "{var} = {t}; ");
        }
    }
    temps.push_str(&sets);
    Ok((temps, depth + 1))
}

/// The fields with their types unknown: the body runs before the types
/// of the values it gives are known.
fn unknown(fields: &Fields) -> Fields {
    (fields.iter())
        .map(|f| Field {
            ty: Ty::Any,
            float: false,
            ..f.clone()
        })
        .collect()
}

/// A literal, or a name that is no field local.
fn reads_no_state(e: &Expr, code: &Code, fields: &Fields) -> bool {
    match &e.kind {
        Kind::Number(_) | Kind::Text(_) | Kind::Bool(_) => true,
        Kind::Path(segments) if segments.len() == 1 => !fields.iter().any(|f| f.var == code.rhai),
        _ => false,
    }
}

/// The stop condition `LAMBDA(acc, test)` on the field locals, and
/// whether it reads the state as a whole. It sees the new state: a field
/// has a static type when its start and every value it gets have it.
fn stopper(cx: &mut Translator<'_>, e: &Expr, fields: &Fields) -> Result<(Code, bool), Error> {
    let (names, body) = lambda(e, 1, "REDUCE")?;
    let mark = cx.mark();
    cx.alias(name_of(names[0], "LAMBDA")?, "()");
    let at = cx.hold_fields(fields);
    let test = cx.expr(body).and_then(|t| cx.guard(&t, "REDUCE"));
    let whole = cx.read_whole(at);
    cx.unbind(mark);
    Ok((test?, whole))
}
