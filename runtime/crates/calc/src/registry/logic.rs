//! Conditions, choices, blank handling, errors and text functions.

use serde_json::json;

use super::{Function, Ty, func};
use crate::{bindings, special};

pub(super) fn functions() -> Vec<Function> {
    let mut all = choices();
    all.extend(connectives());
    all.extend(values());
    all.extend(text());
    all
}

fn choices() -> Vec<Function> {
    vec![
        func("IF", "logic")
            .param("condition", Ty::Boolean)
            .param("then", Ty::Any)
            .param("else", Ty::Any)
            .blank("A blank condition is an error. Only the chosen branch is computed.")
            .describe("`then` when `condition` is TRUE, else `else`.")
            .example("IF(2 > 1, \"yes\", \"no\")", json!("yes"))
            .example("IF(FALSE, 1 / 0, 0)", json!(0))
            .special(special::condition, "(if c { a } else { b })"),
        func("IFS", "logic")
            .param("condition", Ty::Boolean)
            .variadic("value", Ty::Any)
            .shown("IFS(condition, value, …, [otherwise])")
            .blank("A blank condition is an error. Without a TRUE condition and without `otherwise` the result is an error.")
            .describe("The value of the first TRUE condition; an odd last argument is the value when none is TRUE.")
            .example("IFS(5 > 10, \"high\", 5 > 3, \"mid\", \"low\")", json!("mid"))
            .example("IFS(FALSE, 1, 0)", json!(0))
            .special(bindings::ifs, "one loop with `if c { t = v; break; }` per case"),
        func("SWITCH", "logic")
            .param("value", Ty::Any)
            .param("case", Ty::Any)
            .variadic("result", Ty::Any)
            .shown("SWITCH(value, case, result, …, [otherwise])")
            .blank("`value` and `case` compare as `=` does: blank equals only blank. Without a match and without `otherwise` the result is an error.")
            .describe("The result of the first case equal to `value`; an even last argument is the result when none matches. `value` is computed once.")
            .example("SWITCH(2, 1, \"one\", 2, \"two\", \"many\")", json!("two"))
            .example("SWITCH(\"x\", \"a\", 1, 0)", json!(0))
            .special(bindings::switch, "one loop with `if formula_eq(s, c) { t = r; break; }` per case"),
    ]
}

fn connectives() -> Vec<Function> {
    vec![
        func("AND", "logic")
            .variadic("condition", Ty::Boolean)
            .returns(Ty::Boolean)
            .blank("A blank condition is an error.")
            .describe("TRUE when every condition is TRUE; stops at the first FALSE.")
            .example("AND(TRUE, 1 < 2)", json!(true))
            .special(special::and, "c1 && c2 && …"),
        func("OR", "logic")
            .variadic("condition", Ty::Boolean)
            .returns(Ty::Boolean)
            .blank("A blank condition is an error.")
            .describe("TRUE when any condition is TRUE; stops at the first TRUE.")
            .example("OR(FALSE, 1 > 2)", json!(false))
            .special(special::or, "c1 || c2 || …"),
        func("NOT", "logic")
            .param("condition", Ty::Boolean)
            .returns(Ty::Boolean)
            .blank("A blank condition is an error.")
            .describe("TRUE for FALSE and FALSE for TRUE.")
            .example("NOT(FALSE)", json!(true))
            .special(special::not, "!c"),
        func("IN", "logic")
            .param("value", Ty::Any)
            .variadic("candidate", Ty::Any)
            .returns(Ty::Boolean)
            .blank("Blank equals only blank.")
            .describe("TRUE when `value` equals one of the candidates, as `=` compares.")
            .example("IN(\"CH\", \"LI\", \"CH\")", json!(true))
            .special(special::contains, "formula_in(x, [a, b, …])"),
    ]
}

fn values() -> Vec<Function> {
    vec![
        func("ISBLANK", "logic")
            .param("value", Ty::Any)
            .returns(Ty::Boolean)
            .blank("TRUE for blank (a missing field or `null`).")
            .describe("Whether `value` is blank.")
            .example("ISBLANK(BLANK())", json!(true))
            .example("ISBLANK(0)", json!(false))
            .native("formula_isblank"),
        func("COALESCE", "logic")
            .variadic("value", Ty::Any)
            .blank("Skips blank values; blank when all are blank.")
            .describe("The first value that is not blank.")
            .example("COALESCE(BLANK(), 7, 8)", json!(7))
            .special(special::coalesce, "formula_coalesce([a, b, …])"),
        func("BLANK", "logic")
            .blank("Is blank; `null` in JSON.")
            .describe("The blank value, e.g. for an output that is left out.")
            .example("ISBLANK(BLANK())", json!(true))
            .special(special::blank, "()"),
        func("IFERROR", "logic")
            .param("value", Ty::Any)
            .param("fallback", Ty::Any)
            .blank("Blank is no error: a blank `value` is the result.")
            .describe("`value`, or `fallback` when computing `value` fails (a type error, a division by zero, `ERROR`). The deadline and the operation limit still stop the run.")
            .example("IFERROR(1 / 0, -1)", json!(-1))
            .example("IFERROR(5, -1)", json!(5))
            .special(bindings::iferror, "try { t = value; } catch { t = fallback; }"),
        func("ERROR", "logic")
            .param("message", Ty::Text)
            .blank("A blank message is an error of its own.")
            .describe("Stops the formula with `message` as the error; `IFERROR` catches it.")
            .example("IFERROR(ERROR(\"no rate\"), 0)", json!(0))
            .native("formula_error"),
    ]
}

fn text() -> Vec<Function> {
    vec![
        func("LEN", "text")
            .param("text", Ty::Text)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("The number of characters.")
            .example("LEN(\"Grüezi\")", json!(6))
            .native("formula_len"),
        func("LOWER", "text")
            .param("text", Ty::Text)
            .returns(Ty::Text)
            .blank("Blank is an error.")
            .describe("The text in lower case.")
            .example("LOWER(\"AbC\")", json!("abc"))
            .native("formula_lower"),
        func("UPPER", "text")
            .param("text", Ty::Text)
            .returns(Ty::Text)
            .blank("Blank is an error.")
            .describe("The text in upper case.")
            .example("UPPER(\"ch\")", json!("CH"))
            .native("formula_upper"),
    ]
}
