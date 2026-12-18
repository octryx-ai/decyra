//! Names and choices: `LET` as Rhai locals in a block, `IFS` and `SWITCH`
//! as one flat `loop` with a `break` per case (long chains do not nest),
//! `IFERROR` as `try` / `catch`.

use std::fmt::Write as _;

use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{BLOCK, CALL, Code, Translator, string};

type Built = Result<Code, Error>;

/// The name an argument binds: a single word.
pub fn name_of<'e>(e: &'e Expr, what: &str) -> Result<&'e str, Error> {
    match &e.kind {
        Kind::Path(segments) if segments.len() == 1 => Ok(&segments[0]),
        _ => Err(Error::new(e.col, format!("{what} needs a name here"))),
    }
}

/// `LET(a, 1, b, a + 1, a * b)`: each value sees the names before it; a
/// name bound again shadows the earlier one. Plain `let` statements, so a
/// chain of hundreds stays one block deep.
///
/// A name is never assigned again, so it has its value's static type
/// (and float-ness): `NOT(brk)` on `brk, FALSE` is Rhai's `!`, `a > b` on
/// two numbers is Rhai's `>`. Should the typed translation fail (a type
/// check on a branch that may never run), the `LET` is translated again
/// with untyped names: what loaded without the types still loads.
pub fn let_(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    if args.len().is_multiple_of(2) {
        return Err(Error::new(
            col,
            "LET needs pairs of name and value, then the result",
        ));
    }
    if !cx.let_types {
        return let_chain(cx, args, col, false);
    }
    let typed = let_chain(cx, args, col, true);
    if typed.is_ok() {
        return typed;
    }
    cx.let_types = false;
    let untyped = let_chain(cx, args, col, false);
    cx.let_types = true;
    untyped
}

fn let_chain(cx: &mut Translator<'_>, args: &[Expr], col: usize, typed: bool) -> Built {
    let mark = cx.mark();
    let built = bind_all(cx, args, typed);
    let result = built.and_then(|b| cx.expr(&args[args.len() - 1]).map(|r| (b, r)));
    cx.unbind(mark);
    let ((mut body, depth), result) = result?;
    let _ = write!(body, "{} }}", result.rhai);
    Code::new(body, result.ty, col, depth.max(result.depth) + BLOCK)
}

/// The `let` statements of the pairs (the block still open) and their
/// depth; the names stay bound.
fn bind_all(cx: &mut Translator<'_>, args: &[Expr], typed: bool) -> Result<(String, usize), Error> {
    let mut body = String::from("{ ");
    let mut depth = 0;
    for pair in args[..args.len() - 1].chunks(2) {
        let name = name_of(&pair[0], "LET")?;
        let value = cx.expr(&pair[1])?;
        let var = cx.bind(name, pair[0].col)?;
        if typed {
            cx.declare(name, value.ty, value.float);
        }
        depth = depth.max(value.depth);
        let _ = write!(body, "let {var} = {}; ", value.rhai);
    }
    Ok((body, depth))
}

/// One case of a flat choice: when `test` holds, the value is `value`.
struct Case {
    test: String,
    value: String,
}

/// `{ let t = (); loop { if a { t = x; break; } …; t = d; break; } t }`.
fn choose(cx: &mut Translator<'_>, prelude: &str, cases: &[Case], otherwise: &str) -> String {
    let t = cx.temp();
    let mut rhai = format!("{{ {prelude}let {t} = (); loop {{ ");
    for case in cases {
        let _ = write!(rhai, "if {} {{ {t} = {}; break; }} ", case.test, case.value);
    }
    let _ = write!(rhai, "{t} = {otherwise}; break; }} {t} }}");
    rhai
}

/// The type all values agree on, else any.
fn common(values: &[&Code]) -> Ty {
    let first = values.first().map_or(Ty::Any, |c| c.ty);
    if values.iter().all(|c| c.ty == first) {
        first
    } else {
        Ty::Any
    }
}

fn fail(text: &str) -> String {
    format!("formula_error({})", string(text))
}

/// `IFS(c1, v1, c2, v2, …, [otherwise])`: the value of the first true
/// condition; without one and without `otherwise` an error.
pub fn ifs(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = args
        .iter()
        .map(|a| cx.expr(a))
        .collect::<Result<Vec<_>, _>>()?;
    let mut cases = Vec::new();
    let mut values = Vec::new();
    for [condition, value] in codes.as_chunks::<2>().0 {
        let test = cx.guard(condition, "IFS")?;
        cases.push(Case {
            test: test.rhai,
            value: value.rhai.clone(),
        });
        values.push(value);
    }
    let otherwise = match codes.len() % 2 {
        1 => codes[codes.len() - 1].rhai.clone(),
        _ => fail("IFS: no condition is TRUE"),
    };
    let depth = codes.iter().map(|c| c.depth).max().unwrap_or(0) + 3 * BLOCK;
    let rhai = choose(cx, "", &cases, &otherwise);
    Code::new(rhai, common(&values), col, depth)
}

/// `SWITCH(x, v1, r1, v2, r2, …, [otherwise])`: `x` is computed once and
/// compared as `=` compares.
pub fn switch(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = args
        .iter()
        .map(|a| cx.expr(a))
        .collect::<Result<Vec<_>, _>>()?;
    let subject = cx.temp();
    let mut cases = Vec::new();
    let mut values = Vec::new();
    for [case, value] in codes[1..].as_chunks::<2>().0 {
        cx.comparable(&codes[0], case, "SWITCH", case.col)?;
        let test = if cx.mode.loose() {
            format!("loose_eq({subject}, {})", case.rhai)
        } else {
            format!("formula_eq({subject}, {})", case.rhai)
        };
        cases.push(Case {
            test,
            value: value.rhai.clone(),
        });
        values.push(value);
    }
    let otherwise = match codes.len() % 2 {
        0 => codes[codes.len() - 1].rhai.clone(),
        _ => fail("SWITCH: no value matches"),
    };
    let prelude = format!("let {subject} = {}; ", codes[0].rhai);
    let depth = codes.iter().map(|c| c.depth).max().unwrap_or(0) + 3 * BLOCK + CALL;
    let rhai = choose(cx, &prelude, &cases, &otherwise);
    Code::new(rhai, common(&values), col, depth)
}

/// `IFERROR(x, fallback)`: `fallback` when computing `x` fails. Deadline
/// and operation limits still stop the run (Rhai cannot catch them).
pub fn iferror(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let (x, fallback) = (cx.expr(&args[0])?, cx.expr(&args[1])?);
    let t = cx.temp();
    let rhai = format!(
        "{{ let {t} = (); try {{ {t} = {}; }} catch {{ {t} = {}; }} {t} }}",
        x.rhai, fallback.rhai
    );
    let ty = common(&[&x, &fallback]);
    Code::new(rhai, ty, col, x.depth.max(fallback.depth) + 2 * BLOCK)
}
