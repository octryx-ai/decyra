//! What the expansion of a `loop` entry (`config::groups::loops`) writes
//! for a set name inside the loop: `TYPED__("x", value)` stores `value` as
//! `x`'s declared type (as an assignment outside a loop does) and
//! `INITIAL__("x")` is `x`'s starting value (its type's default, blank when
//! untyped). Written by the expansion only; plain outside a set.

use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{Code, Translator};

type Built = Result<Code, Error>;

/// `TYPED__(name, value)` or `INITIAL__(name)`; `None` for any other call.
pub fn typed(cx: &mut Translator<'_>, name: &str, args: &[Expr]) -> Option<Built> {
    let col = args.first().map_or(1, |a| a.col);
    match (name, args) {
        ("TYPED__", [target, value]) => Some(store(cx, target, value, col)),
        ("INITIAL__", [target]) => Some(initial(cx, target, col)),
        _ => None,
    }
}

fn store(cx: &mut Translator<'_>, target: &Expr, value: &Expr, col: usize) -> Built {
    let name = text(target)?;
    let value = cx.expr(value)?;
    let Some(types) = cx.types.clone().filter(|t| t.has(name)) else {
        return Ok(value);
    };
    let (ty, float) = types.kind(name);
    let mut code = Code::new(
        types.store(name, &value.rhai, value.float),
        ty,
        col,
        value.depth + 1,
    )?;
    code.float = float;
    Ok(code)
}

fn initial(cx: &Translator<'_>, target: &Expr, col: usize) -> Built {
    let name = text(target)?;
    match cx.types.as_ref().filter(|t| t.has(name)) {
        Some(types) => {
            let (ty, float) = types.kind(name);
            let mut code = Code::new(types.initial(name), ty, col, 1)?;
            code.float = float;
            Ok(code)
        }
        None => Code::new("()".into(), Ty::Any, col, 1),
    }
}

fn text(e: &Expr) -> Result<&str, Error> {
    match &e.kind {
        Kind::Text(name) => Ok(name),
        _ => Err(Error::new(e.col, "a loop's set name as text")),
    }
}
