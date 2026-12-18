//! Time spans as seconds: `MINUTES`, `HOURS`, `DAYS`, `WEEKS`. A constant
//! argument folds at compile time, so `HOURS(12)` is `43200` in the
//! compiled program and in a filter `where`.

use serde_json::json;

use super::{Function, Ty, func};
use crate::special;

pub(super) fn functions() -> Vec<Function> {
    vec![
        func("MINUTES", "time")
            .param("n", Ty::Number)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("`n` minutes as seconds (×60); a constant `n` folds at compile time.")
            .example("MINUTES(2)", json!(120))
            .special(special::minutes, "formula_mul(n, 60)"),
        func("HOURS", "time")
            .param("n", Ty::Number)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("`n` hours as seconds (×3600); a constant `n` folds at compile time.")
            .example("HOURS(12)", json!(43200))
            .special(special::hours, "formula_mul(n, 3600)"),
        func("DAYS", "time")
            .param("n", Ty::Number)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("`n` days as seconds (×86400); a constant `n` folds at compile time.")
            .example("DAYS(1)", json!(86400))
            .special(special::days, "formula_mul(n, 86400)"),
        func("WEEKS", "time")
            .param("n", Ty::Number)
            .returns(Ty::Number)
            .blank("Blank is an error.")
            .describe("`n` weeks as seconds (×604800); a constant `n` folds at compile time.")
            .example("WEEKS(1)", json!(604_800))
            .special(special::weeks, "formula_mul(n, 604800)"),
    ]
}
