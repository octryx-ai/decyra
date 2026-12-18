//! Functions the translator compiles into Rhai itself: lazy conditions,
//! short-circuit logic, comparisons that need both sides' types, and
//! literals of lists and records.

use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::registry::Ty;
use crate::translate::{ARRAY_CALL, CALL, Code, IF, Translator, deepest, string};

type Built = Result<Code, Error>;

fn all(cx: &mut Translator<'_>, args: &[Expr]) -> Result<Vec<Code>, Error> {
    args.iter().map(|a| cx.expr(a)).collect()
}

/// `MINUTES/HOURS/DAYS/WEEKS(n)` as seconds: a constant argument folds to
/// the number at compile time, else a runtime multiply.
pub fn minutes(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    duration(cx, args, col, 60)
}

pub fn hours(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    duration(cx, args, col, 3600)
}

pub fn days(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    duration(cx, args, col, 86_400)
}

pub fn weeks(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    duration(cx, args, col, 604_800)
}

/// `n` seconds times `k`: a numeric literal folds (integer stays integer,
/// as `formula_mul` would), anything else is `formula_mul(n, k)`.
#[allow(
    clippy::cast_precision_loss,
    reason = "k is one of four small constants"
)]
fn duration(cx: &mut Translator<'_>, args: &[Expr], col: usize, k: i64) -> Built {
    if let Kind::Number(text) = &args[0].kind {
        let t = text.replace('_', "");
        let float = t.contains(['.', 'e', 'E']);
        let literal = if float {
            let v = t.parse::<f64>().map_err(|_| Error::new(col, "a number"))? * k as f64;
            if v.fract() == 0.0 {
                format!("{v:.1}")
            } else {
                format!("{v}")
            }
        } else {
            let n = t.parse::<i64>().map_err(|_| Error::new(col, "a number"))?;
            n.checked_mul(k)
                .ok_or_else(|| Error::new(col, "the time span is too large"))?
                .to_string()
        };
        let mut code = Code::new(literal, Ty::Number, col, 1)?;
        code.float = float;
        return Ok(code);
    }
    let x = cx.expr(&args[0])?;
    cx.expect(&x, Ty::Number, "a time span")?;
    let mut code = Code::new(
        cx.numeric("mul", &[&x.rhai, &k.to_string()]),
        Ty::Number,
        col,
        x.depth + CALL,
    )?;
    code.float = x.float;
    Ok(code)
}

/// `IF(cond, a, b)` as a Rhai `if`: only the chosen branch runs.
pub fn condition(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = all(cx, args)?;
    let test = cx.guard(&codes[0], "IF")?;
    let (yes, no) = (&codes[1], &codes[2]);
    let ty = if yes.ty == no.ty { yes.ty } else { Ty::Any };
    let rhai = format!(
        "(if {} {{ {} }} else {{ {} }})",
        test.rhai, yes.rhai, no.rhai
    );
    Code::new(rhai, ty, col, test.depth.max(yes.depth).max(no.depth) + IF)
}

pub fn and(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    logic(cx, args, col, "AND", " && ")
}

pub fn or(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    logic(cx, args, col, "OR", " || ")
}

/// `AND` / `OR` with Rhai's short-circuit operators; each one is a level.
fn logic(cx: &mut Translator<'_>, args: &[Expr], col: usize, name: &str, op: &str) -> Built {
    let codes = all(cx, args)?;
    let parts = codes
        .iter()
        .map(|a| cx.boolean(a, name))
        .collect::<Result<Vec<_>, _>>()?;
    let rhai: Vec<&str> = parts.iter().map(|p| p.rhai.as_str()).collect();
    let depth = deepest(&parts) + CALL + parts.len() - 1;
    Code::new(format!("({})", rhai.join(op)), Ty::Boolean, col, depth)
}

pub fn not(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let x = cx.expr(&args[0])?;
    let x = cx.boolean(&x, "NOT")?;
    Code::new(format!("!{}", x.rhai), Ty::Boolean, col, x.depth + 1)
}

/// `IN(x, a, b, …)`: `x` equals one of the rest, as `=` compares.
pub fn contains(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = all(cx, args)?;
    let (x, rest) = (&codes[0], &codes[1..]);
    for item in rest {
        cx.comparable(x, item, "IN", item.col)?;
    }
    let rhai = cx.numeric("in", &[&x.rhai, &array(rest)]);
    Code::new(rhai, Ty::Boolean, col, deepest(&codes) + ARRAY_CALL)
}

/// `COALESCE(a, b, …)`: the first that is not blank; typed when all agree.
pub fn coalesce(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = all(cx, args)?;
    let first = codes[0].ty;
    let ty = if codes.iter().all(|c| c.ty == first) {
        first
    } else {
        Ty::Any
    };
    let rhai = format!("formula_coalesce({})", array(&codes));
    Code::new(rhai, ty, col, deepest(&codes) + ARRAY_CALL)
}

pub fn blank(_: &mut Translator<'_>, _: &[Expr], col: usize) -> Built {
    Code::new("()".into(), Ty::Any, col, 1)
}

/// `NOW()`: the run's start time, `meta.now` in epoch milliseconds: the
/// same value in every step of a run, and settable in simulations and
/// tests. A library function has only its parameters, so no clock.
pub fn now(cx: &mut Translator<'_>, _: &[Expr], col: usize) -> Built {
    if cx.pure {
        return Err(Error::new(
            col,
            "NOW is no parameter of the function: pass the time in",
        ));
    }
    let root = crate::roots::local(cx, "meta".to_owned());
    Code::new(format!("{root}?[\"now\"]"), Ty::Number, col, 2)
}

pub fn list(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let codes = all(cx, args)?;
    Code::new(array(&codes), Ty::List, col, deepest(&codes) + ARRAY_CALL)
}

/// `RECORD("a", 1, "b", x)`: names are text literals.
pub fn record(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    if !args.len().is_multiple_of(2) {
        return Err(Error::new(col, "RECORD needs pairs of name and value"));
    }
    let mut fields = Vec::new();
    let mut depth = 0;
    for pair in args.chunks(2) {
        let Kind::Text(name) = &pair[0].kind else {
            return Err(Error::new(
                pair[0].col,
                "RECORD needs a text name, e.g. \"amount\"",
            ));
        };
        let value = cx.expr(&pair[1])?;
        depth = depth.max(value.depth);
        fields.push(format!("{}: {}", string(name), value.rhai));
    }
    let rhai = format!("#{{{}}}", fields.join(", "));
    Code::new(rhai, Ty::Record, col, depth + ARRAY_CALL)
}

/// `BLOCK("name", input)`: a block of the bundle by its literal name.
pub fn block(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Built {
    let Kind::Text(name) = &args[0].kind else {
        return Err(Error::new(
            args[0].col,
            "BLOCK needs the block's name as text",
        ));
    };
    let input = cx.expr(&args[1])?;
    let rhai = format!("run_block({}, {})", string(name), input.rhai);
    Code::new(rhai, Ty::Any, col, input.depth + CALL)
}

/// `GET(name, "field")` on a set name that holds only records the set
/// builds, or blank (`Translator::hold_map`): Rhai's `?[…]` reads the field
/// in place, where `formula_get` takes (copies) the whole record.
pub fn field(cx: &mut Translator<'_>, name: &str, args: &[Expr]) -> Option<Built> {
    if let Some(built) = crate::loops::typed(cx, name, args) {
        return Some(built);
    }
    let [record, key] = args else { return None };
    let (Kind::Path(segments), Kind::Text(key)) = (&record.kind, &key.kind) else {
        return None;
    };
    if !name.eq_ignore_ascii_case("GET") || segments.len() != 1 || !cx.holds_map(&segments[0]) {
        return None;
    }
    Some(cx.expr(record).and_then(|r| {
        let rhai = format!("{}?[{}]", r.rhai, string(key));
        Code::new(rhai, Ty::Any, record.col, r.depth + 1)
    }))
}

pub fn lambda(_: &mut Translator<'_>, _: &[Expr], col: usize) -> Built {
    Err(Error::new(
        col,
        "LAMBDA can only be an argument of MAP, FILTER, REDUCE or SCAN",
    ))
}

pub fn array(args: &[Code]) -> String {
    let items: Vec<&str> = args.iter().map(|a| a.rhai.as_str()).collect();
    format!("[{}]", items.join(", "))
}
