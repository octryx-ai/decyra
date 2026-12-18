//! Operators: Rhai's own for values known to be numbers and, in loose
//! mode, for `=` / `<>` against text no other value reads as; else the
//! `formula_*` helpers that check run-time types (`runtime.rs`).
//!
//! Arithmetic of the strict mode stays with the helpers even on known
//! numbers: integers that overflow continue as floats (Rhai's `+` stops
//! with an error), and a result that is no finite number is an error
//! (Rhai's float `+` gives `inf`).

use crate::lexer::{Error, Op};
use crate::mode::Numbers;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{Code, Translator};

impl Translator<'_> {
    /// Rhai, type and whether the result is always a float.
    /// `text` is a text literal on either side, if any.
    pub fn binary(
        &self,
        op: Op,
        (a, b): (&Code, &Code),
        text: Option<&str>,
        col: usize,
    ) -> Result<(String, Ty, bool), Error> {
        if let Some(native) = self.native(op, a, b) {
            return Ok(native);
        }
        if let Some(rhai) = self.loose_text(op, a, b, text) {
            return Ok((rhai, Ty::Boolean, false));
        }
        // The helpers give a float when either number is one (`/` always).
        let float = op == Op::Div
            || matches!(op, Op::Add | Op::Sub | Op::Mul | Op::Pow) && (a.float || b.float);
        self.helper(op, a, b, col)
            .map(|(rhai, ty)| (rhai, ty, float))
    }

    /// Two values known to be numbers compare with Rhai's own operators;
    /// in the NaN mode, where any float is a result, a float also computes
    /// with them (`+ - *`; `/` and `^` keep the helpers' rules).
    fn native(&self, op: Op, a: &Code, b: &Code) -> Option<(String, Ty, bool)> {
        if a.ty != Ty::Number || b.ty != Ty::Number {
            return None;
        }
        let (x, y) = (&a.rhai, &b.rhai);
        let compare = |sym: &str| Some((format!("({x} {sym} {y})"), Ty::Boolean, false));
        let nan = self.mode.numbers == Numbers::Nan && (a.float || b.float);
        let arith = |sym: &str| nan.then(|| (format!("({x} {sym} {y})"), Ty::Number, true));
        match op {
            Op::Eq => compare("=="),
            Op::Ne => compare("!="),
            Op::Lt => compare("<"),
            Op::Le => compare("<="),
            Op::Gt => compare(">"),
            Op::Ge => compare(">="),
            Op::Add => arith("+"),
            Op::Sub => arith("-"),
            Op::Mul => arith("*"),
            _ => None,
        }
    }

    /// Loose `=` and `<>` against a text literal that no number, boolean
    /// or blank reads as (`loose_eq` compares their text: `3`, `1.5`,
    /// `1e+16`, `inf`, `1`, `""`): equal only to the same text, as Rhai's
    /// own `==` has it (values of other types are never equal to text).
    fn loose_text(&self, op: Op, a: &Code, b: &Code, text: Option<&str>) -> Option<String> {
        let numeric = |c: char| c.is_ascii_digit() || "+-.einfa".contains(c);
        let safe = text.is_some_and(|t| t.chars().any(|c| !numeric(c)));
        let sym = match op {
            Op::Eq => "==",
            Op::Ne => "!=",
            _ => return None,
        };
        (self.mode.loose() && safe).then(|| format!("({} {sym} {})", a.rhai, b.rhai))
    }

    fn helper(&self, op: Op, a: &Code, b: &Code, col: usize) -> Result<(String, Ty), Error> {
        let what = format!("`{}`", op.symbol());
        let (x, y) = (a.rhai.as_str(), b.rhai.as_str());
        let arith = |name| -> Result<(String, Ty), Error> {
            self.expect(a, Ty::Number, &what)?;
            self.expect(b, Ty::Number, &what)?;
            Ok((self.numeric(name, &[x, y]), Ty::Number))
        };
        match op {
            Op::Pow => arith("pow"),
            Op::Mul => arith("mul"),
            Op::Div => arith("div"),
            Op::Add => arith("add"),
            Op::Sub => arith("sub"),
            Op::Concat => Ok((format!("formula_concat({x}, {y})"), Ty::Text)),
            _ if self.mode.loose() => Ok((loose(op, x, y), Ty::Boolean)),
            Op::Eq | Op::Ne => {
                self.comparable(a, b, &what, col)?;
                let name = if op == Op::Eq { "eq" } else { "ne" };
                Ok((format!("formula_{name}({x}, {y})"), Ty::Boolean))
            }
            _ => {
                ordered(a, &what)?;
                ordered(b, &what)?;
                self.comparable(a, b, &what, col)?;
                let name = match op {
                    Op::Lt => "lt",
                    Op::Le => "le",
                    Op::Gt => "gt",
                    _ => "ge",
                };
                Ok((format!("formula_{name}({x}, {y})"), Ty::Boolean))
            }
        }
    }
}

/// The text literal on either side of an operator, if any.
pub fn text_literal<'e>(a: &'e Expr, b: &'e Expr) -> Option<&'e str> {
    [a, b].into_iter().find_map(|x| match &x.kind {
        Kind::Text(t) => Some(t.as_str()),
        _ => None,
    })
}

/// Comparisons of the loose mode (`loose_eq`, `loose_lt`).
fn loose(op: Op, x: &str, y: &str) -> String {
    match op {
        Op::Eq => format!("loose_eq({x}, {y})"),
        Op::Ne => format!("!loose_eq({x}, {y})"),
        Op::Lt => format!("loose_lt({x}, {y})"),
        Op::Le => format!("!loose_lt({y}, {x})"),
        Op::Gt => format!("loose_lt({y}, {x})"),
        _ => format!("!loose_lt({x}, {y})"),
    }
}

pub fn wanted(ty: Ty) -> &'static str {
    match ty {
        Ty::Number => "numbers",
        Ty::Boolean => "TRUE or FALSE",
        Ty::Text => "text",
        Ty::List => "a list",
        Ty::Record => "a record",
        Ty::Matrix => "a matrix",
        Ty::Any => "values",
    }
}

fn ordered(code: &Code, what: &str) -> Result<(), Error> {
    if matches!(code.ty, Ty::Number | Ty::Text | Ty::Any) {
        return Ok(());
    }
    Err(Error::new(
        code.col,
        format!("{what} needs numbers or text, got {}", code.ty.name()),
    ))
}
