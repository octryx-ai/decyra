//! `MAP`, `FILTER`, `REDUCE` and `SCAN` with a `LAMBDA`: compiled to a
//! Rhai `for` loop over the items, the lambda's parameters as loop locals.
//! No closures: the loop runs under the script's deadline and operation
//! limit like any other loop. Items are those of a list, or the rows of a
//! native matrix as records by column name (`formula_items`).

use std::fmt::Write as _;

use crate::bindings::name_of;
use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{BLOCK, Code, Translator};

mod shape;
mod state;

pub use shape::builds_record;

type Built = Result<Code, Error>;

/// Loop and block around a lambda's body.
const LOOP: usize = 3 * BLOCK;

/// The parameter names and body of `LAMBDA(a, b, body)` with `count` names.
fn lambda<'e>(e: &'e Expr, count: usize, what: &str) -> Result<(Vec<&'e Expr>, &'e Expr), Error> {
    let wrong = || {
        let names = ["x", "acc, x"][count.min(2) - 1];
        Error::new(e.col, format!("{what} needs LAMBDA({names}, …) here"))
    };
    let Kind::Call(name, args) = &e.kind else {
        return Err(wrong());
    };
    if !name.eq_ignore_ascii_case("LAMBDA") || args.len() != count + 1 {
        return Err(wrong());
    }
    Ok((args[..count].iter().collect(), &args[count]))
}

/// `MAP(list, LAMBDA(x, f))`: the list of `f` for each item.
pub fn map(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let items = cx.expr(&args[0])?;
    let ([x], body) = one(&args[1], "MAP")?;
    let (r, mark) = (cx.temp(), cx.mark());
    let var = cx.bind(name_of(x, "LAMBDA")?, x.col)?;
    let body = cx.expr(body);
    cx.unbind(mark);
    let body = body?;
    let rhai = format!(
        "{{ let {r} = []; for {var} in formula_items({}) {{ {r}.push({}); }} {r} }}",
        items.rhai, body.rhai
    );
    Code::new(rhai, Ty::List, col, items.depth.max(body.depth) + LOOP)
}

/// `FILTER(list, LAMBDA(x, test))`: the items for which `test` is TRUE.
pub fn filter(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let items = cx.expr(&args[0])?;
    let ([x], body) = one(&args[1], "FILTER")?;
    let (r, mark) = (cx.temp(), cx.mark());
    let var = cx.bind(name_of(x, "LAMBDA")?, x.col)?;
    let test = cx.expr(body).and_then(|t| cx.guard(&t, "FILTER"));
    cx.unbind(mark);
    let test = test?;
    let rhai = format!(
        "{{ let {r} = []; for {var} in formula_items({}) {{ if {} {{ {r}.push({var}); }} }} {r} }}",
        items.rhai, test.rhai
    );
    Code::new(rhai, Ty::List, col, items.depth.max(test.depth) + LOOP)
}

fn one<'e>(e: &'e Expr, what: &str) -> Result<([&'e Expr; 1], &'e Expr), Error> {
    let (names, body) = lambda(e, 1, what)?;
    Ok(([names[0]], body))
}

pub fn reduce(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    if let Some(built) = state::reduce(cx, args, col) {
        return built;
    }
    fold(cx, args, col, false)
}

pub fn scan(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    fold(cx, args, col, true)
}

/// `REDUCE(initial, list, LAMBDA(acc, x, next), [LAMBDA(acc, stop)])`:
/// `acc` starts at `initial` and becomes `next` for each item; when `stop`
/// is TRUE for the new `acc`, the rest is skipped. `SCAN` gives every
/// `acc` as a list. `acc` may be anything, also a record holding a matrix.
fn fold(cx: &mut Translator<'_>, args: &[Expr], col: usize, every: bool) -> Built {
    let what = if every { "SCAN" } else { "REDUCE" };
    let (initial, items) = (cx.expr(&args[0])?, cx.expr(&args[1])?);
    let (names, body) = lambda(&args[2], 2, what)?;
    let (r, mark) = (cx.temp(), cx.mark());
    let acc = cx.bind(name_of(names[0], "LAMBDA")?, names[0].col)?;
    let x = cx.bind(name_of(names[1], "LAMBDA")?, names[1].col)?;
    let next = cx.expr(body);
    cx.unbind(mark);
    let next = next?;
    let stop = args
        .get(3)
        .map(|s| stopper(cx, s, &acc, what))
        .transpose()?;
    let mut rhai = format!("{{ let {acc} = {}; ", initial.rhai);
    if every {
        let _ = write!(rhai, "let {r} = []; ");
    }
    let _ = write!(
        rhai,
        "for {x} in formula_items({}) {{ {acc} = {}; ",
        items.rhai, next.rhai
    );
    if every {
        let _ = write!(rhai, "{r}.push({acc}); ");
    }
    if let Some(stop) = &stop {
        let _ = write!(rhai, "if {} {{ break; }} ", stop.rhai);
    }
    let result = if every { &r } else { &acc };
    let _ = write!(rhai, "}} {result} }}");
    let inner = [&initial, &items, &next]
        .iter()
        .map(|c| c.depth)
        .max()
        .unwrap_or(0);
    let depth = inner.max(stop.as_ref().map_or(0, |s| s.depth)) + LOOP;
    let ty = if every { Ty::List } else { Ty::Any };
    Code::new(rhai, ty, col, depth)
}

/// The stop condition `LAMBDA(acc, test)`, its name bound to `acc`.
fn stopper(cx: &mut Translator<'_>, e: &Expr, acc: &str, what: &str) -> Result<Code, Error> {
    let (names, body) = lambda(e, 1, what)?;
    let mark = cx.mark();
    cx.alias(name_of(names[0], "LAMBDA")?, acc);
    let test = cx.expr(body).and_then(|t| cx.guard(&t, what));
    cx.unbind(mark);
    test
}

/// Short-circuit at the first witness (exists) or counterexample (all).
pub fn quantify(cx: &mut Translator<'_>, args: &[Expr], col: usize, all: bool) -> Built {
    let items = cx.expr(&args[0])?;
    let what = if all { "all" } else { "exists" };
    let ([x], body) = one(&args[1], what)?;
    let (r, mark) = (cx.temp(), cx.mark());
    let var = cx.bind(name_of(x, "LAMBDA")?, x.col)?;
    let test = cx.expr(body).and_then(|t| cx.boolean(&t, what));
    cx.unbind(mark);
    let test = test?;
    let hit = !all;
    let rhai = format!(
        "{{ let {r} = {all}; for {var} in formula_items({}) {{ if ({}) == {hit} {{ {r} = {hit}; break; }} }} {r} }}",
        items.rhai, test.rhai
    );
    Code::new(
        rhai,
        Ty::Boolean,
        col,
        items.depth.max(test.depth) + LOOP + 2,
    )
}
