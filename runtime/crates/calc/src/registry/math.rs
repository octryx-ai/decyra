//! Numbers: rounding, extremes, sums and the NaN helpers.

use serde_json::json;

use super::{Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = numbers();
    all.extend(nan());
    all
}

fn numbers() -> Vec<Function> {
    vec![
        func("ROUND", "math")
            .param("x", Ty::Number)
            .optional("digits", Ty::Number, "0")
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("`x` rounded half away from zero to `digits` decimals (default 0; negative: tens, hundreds …), on the decimal value a spreadsheet shows (15 significant digits). Integers stay integers.")
            .example("ROUND(2.675, 2)", json!(2.68))
            .example("ROUND(1250, -2)", json!(1300))
            .native("formula_round"),
        func("MIN", "math")
            .variadic("value", Ty::Any)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("The smallest number, as given. `MIN(matrix, column)` is the smallest number of a matrix column (0 for no rows).")
            .example("MIN(3, 1.5, 2)", json!(1.5))
            .listed("formula_min"),
        func("MAX", "math")
            .variadic("value", Ty::Any)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("The largest number, as given. `MAX(matrix, column)` is the largest number of a matrix column (0 for no rows).")
            .example("MAX(1, 4)", json!(4))
            .listed("formula_max"),
        func("ABS", "math")
            .param("x", Ty::Number)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("The absolute value.")
            .example("ABS(-4)", json!(4))
            .native("formula_abs"),
        func("SUM", "math")
            .variadic("value", Ty::Any)
            .returns(Ty::Number)
            .blank("Blank is an error, also inside a list.")
            .describe("The sum of the numbers; a list adds its items.")
            .example("SUM(1, 2.5, LIST(3, 4))", json!(10.5))
            .example("SUM(LIST())", json!(0))
            .listed("formula_sum"),
    ]
}

fn nan() -> Vec<Function> {
    vec![
        func("NAN", "math")
            .returns(Ty::Number)
            .blank("–")
            .describe("Not a number (NaN); `null` in JSON.")
            .example("ISNAN(NAN())", json!(true))
            .native("formula_nan"),
        func("ISNAN", "math")
            .param("x", Ty::Any)
            .returns(Ty::Boolean)
            .blank("FALSE for blank.")
            .describe("Whether `x` is NaN. Anything that is no number is not NaN.")
            .example("ISNAN(1)", json!(false))
            .native("formula_isnan"),
        func("ISFINITE", "math")
            .param("x", Ty::Any)
            .returns(Ty::Boolean)
            .blank("FALSE for blank.")
            .describe("Whether `x` is a number other than NaN, +inf and -inf.")
            .example("ISFINITE(1 / 3)", json!(true))
            .example("ISFINITE(NAN())", json!(false))
            .native("formula_isfinite"),
        func("NAN_TO_NUM", "math")
            .param("x", Ty::Any)
            .optional("replacement", Ty::Number, "0")
            .returns(Ty::Number)
            .blank("Blank becomes `replacement`.")
            .describe("`x` when it is a finite number, else `replacement` (default 0): NaN, ±inf and blank.")
            .example("NAN_TO_NUM(NAN(), -1)", json!(-1))
            .example("NAN_TO_NUM(2.5)", json!(2.5))
            .native("formula_nan_to_num"),
    ]
}
