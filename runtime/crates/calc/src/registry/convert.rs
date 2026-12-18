//! Conversions with the rules of loose values (`decyra_values::loose`): a
//! value read as a number, text, truth value or category, and a number
//! cut to a range. Each is one native call, as a typed name of a set
//! stores its values (`typed.rs`).

use decyra_values::loose::Round;
use serde_json::json;

use super::{Function, Ty, func};
use crate::lexer::Error;
use crate::parser::{Expr, Kind};
use crate::translate::{CALL, Code, Translator, deepest};

pub(super) fn functions() -> Vec<Function> {
    let mut all = scalars();
    all.extend(ranges());
    all
}

fn scalars() -> Vec<Function> {
    vec![
        func("TO_NUM", "convert")
            .param("x", Ty::Any)
            .returns(Ty::Number)
            .floats()
            .blank("Blank is 0.")
            .describe("`x` as a decimal number: numbers as they are, TRUE 1, FALSE 0, text read leniently (spaces around it are ignored; text that is no finite number is 0), anything else 0.")
            .example("TO_NUM(\" 12.5 \")", json!(12.5))
            .example("TO_NUM(TRUE)", json!(1.0))
            .example("TO_NUM(\"abc\")", json!(0.0))
            .native("to_num"),
        func("TO_TEXT", "convert")
            .param("x", Ty::Any)
            .returns(Ty::Text)
            .blank("Blank is \"\".")
            .describe("`x` as text: text as it is, a whole number below 1e15 without decimals (`3`), other numbers in their shortest form (`0.5`, `1e+16`), TRUE \"1\", FALSE \"0\", anything else \"\".")
            .example("TO_TEXT(3.0)", json!("3"))
            .example("TO_TEXT(0.5)", json!("0.5"))
            .example("TO_TEXT(TRUE)", json!("1"))
            .native("to_text"),
        func("TO_BOOL", "convert")
            .param("x", Ty::Any)
            .returns(Ty::Boolean)
            .blank("Blank is FALSE.")
            .describe("`x` as a truth value: numbers other than 0 (NaN too), text other than \"\", \"0\", \"false\" and \"False\"; anything else is FALSE.")
            .example("TO_BOOL(\"0\")", json!(false))
            .example("TO_BOOL(\"no\")", json!(true))
            .example("TO_BOOL(2)", json!(true))
            .native("to_truth"),
        func("TO_CATEGORY", "convert")
            .param("x", Ty::Any)
            .param("categories", Ty::List)
            .param("default", Ty::Any)
            .blank("Blank is `default`.")
            .describe("`x` as one of `categories`: a name in the list as it is, or a position in it (a number, or text of a whole number; 0 is the first), else `default`.")
            .example("TO_CATEGORY(\"mid\", LIST(\"low\", \"mid\", \"high\"), \"low\")", json!("mid"))
            .example("TO_CATEGORY(2, LIST(\"low\", \"mid\", \"high\"), \"low\")", json!("high"))
            .example("TO_CATEGORY(\"x\", LIST(\"low\", \"mid\"), \"low\")", json!("low"))
            .native("to_category"),
    ]
}

fn ranges() -> Vec<Function> {
    vec![
        func("INT_IN", "convert")
            .param("x", Ty::Any)
            .param("lo", Ty::Number)
            .param("hi", Ty::Number)
            .optional("round", Ty::Text, "\"truncate\"")
            .returns(Ty::Number)
            .floats()
            .blank("Blank `x` is 0.")
            .describe("`x` read as `TO_NUM` reads it, made whole (`round`: \"truncate\" towards zero (default), \"halfUp\" half away from zero, \"halfEven\" half to even), then limited to `lo` … `hi`. NaN stays NaN. A decimal number, as an `int` of a set stores it.")
            .example("INT_IN(2.7, 0, 9)", json!(2.0))
            .example("INT_IN(\"15\", 0, 9)", json!(9.0))
            .example("INT_IN(2.5, 0, 9, \"halfEven\")", json!(2.0))
            .special(int_in, "to_int_in(x, lo, hi, [round])"),
        func("NUM_IN", "convert")
            .param("x", Ty::Any)
            .param("lo", Ty::Any)
            .param("hi", Ty::Any)
            .returns(Ty::Number)
            .floats()
            .blank("A blank bound is open; blank `x` is 0.")
            .describe("`x` read as `TO_NUM` reads it, raised to `lo`, then lowered to `hi`.")
            .example("NUM_IN(5.5, 0, 1)", json!(1.0))
            .example("NUM_IN(-3, BLANK(), 10)", json!(-3.0))
            .native("to_num_in"),
    ]
}

/// `to_int_in` takes its bounds as floats: a whole literal is written as
/// a float, any other bound not known to be a float is read with `to_num`.
fn int_in(cx: &mut Translator<'_>, args: &[Expr], col: usize) -> Result<Code, Error> {
    let codes = args
        .iter()
        .map(|a| cx.expr(a))
        .collect::<Result<Vec<_>, _>>()?;
    let mut parts = vec![codes[0].rhai.clone()];
    for bound in &codes[1..3] {
        cx.expect(bound, Ty::Number, "INT_IN")?;
        parts.push(match bound.rhai.parse::<i64>() {
            _ if bound.float => bound.rhai.clone(),
            Ok(whole) => format!("{whole}.0"),
            Err(_) => format!("to_num({})", bound.rhai),
        });
    }
    if let (Some(round), Some(arg)) = (codes.get(3), args.get(3)) {
        cx.expect(round, Ty::Text, "INT_IN")?;
        if let Kind::Text(name) = &arg.kind {
            Round::parse(name).map_err(|e| Error::new(arg.col, format!("INT_IN: {e}")))?;
        }
        parts.push(round.rhai.clone());
    }
    let rhai = format!("to_int_in({})", parts.join(", "));
    let mut code = Code::new(rhai, Ty::Number, col, deepest(&codes) + 2 * CALL)?;
    code.float = true;
    Ok(code)
}
