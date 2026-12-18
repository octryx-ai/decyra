//! Registry entries of the function packs: More math.

use serde_json::json;

use super::{BLANK, Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = math_whole();
    all.extend(math_round());
    all.extend(math_powers());
    all.extend(math_other());
    all
}

fn math_whole() -> Vec<Function> {
    vec![
        func("FLOOR", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The largest whole number not above `x`.")
            .example("FLOOR(-2.5)", json!(-3.0))
            .native("formula_floor"),
        func("CEILING", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The smallest whole number not below `x`.")
            .example("CEILING(2.1)", json!(3.0))
            .native("formula_ceiling"),
        func("TRUNC", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("`x` without its decimals (towards zero).")
            .example("TRUNC(-2.7)", json!(-2.0))
            .native("formula_trunc"),
    ]
}

fn math_round() -> Vec<Function> {
    vec![
        func("ROUND_EVEN", "math")
            .param("x", Ty::Number)
            .optional("digits", Ty::Number, "0")
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("`x` rounded half to even (banker's rounding) to `digits` decimals (default 0). Integers stay integers when `digits >= 0`.")
            .example("ROUND_EVEN(2.5)", json!(2.0))
            .example("ROUND_EVEN(3.5)", json!(4.0))
            .example("ROUND_EVEN(-2.5)", json!(-2.0))
            .native("formula_round_even"),
        func("MOD", "math")
            .param("x", Ty::Number)
            .param("divisor", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The remainder of `x / divisor` with the sign of the divisor, as a spreadsheet computes it; division by 0 is an error.")
            .example("MOD(7, 3)", json!(1))
            .example("MOD(-7, 3)", json!(2))
            .native("formula_mod"),
    ]
}

fn math_powers() -> Vec<Function> {
    vec![
        func("POWER", "math")
            .param("x", Ty::Number)
            .param("exponent", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("`x` to the power of `exponent` (as `^`); a result that is no finite number is an error.")
            .example("POWER(2, 10)", json!(1024.0))
            .native("formula_power"),
        func("SQRT", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The square root; a negative `x` is an error.")
            .example("SQRT(16)", json!(4.0))
            .native("formula_sqrt"),
        func("EXP", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("e to the power of `x`.")
            .example("EXP(0)", json!(1.0))
            .native("formula_exp"),
        func("LN", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The natural logarithm; `x` must be positive.")
            .example("LN(1)", json!(0.0))
            .native("formula_ln"),
    ]
}

fn math_other() -> Vec<Function> {
    vec![
        func("LOG10", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The logarithm to base 10; `x` must be positive.")
            .example("LOG10(1000)", json!(3.0))
            .native("formula_log10"),
        func("SIGN", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("1 for a positive, -1 for a negative number, 0 for zero.")
            .example("SIGN(-0.5)", json!(-1))
            .native("formula_sign"),
        func("CLAMP", "math")
            .param("x", Ty::Number)
            .param("low", Ty::Number)
            .param("high", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("`x` limited to the range `low` … `high`; `low` above `high` is an error.")
            .example("CLAMP(300, 0, 255)", json!(255))
            .native("formula_clamp"),
    ]
}
