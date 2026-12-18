//! Registry entries of the function packs: Dates on epoch seconds (`UTC`).

use serde_json::json;

use super::{BLANK, Function, Ty, func};
use crate::special;

pub(super) fn functions() -> Vec<Function> {
    let mut all = parts();
    all.extend(spans());
    all
}

fn parts() -> Vec<Function> {
    const T: &str = "Times are epoch seconds (UTC).";
    vec![
        func("DATE", "date")
            .param("year", Ty::Number)
            .param("month", Ty::Number)
            .param("day", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The epoch seconds of midnight UTC on a calendar date; month 1–12, day 1–31 (a day past the month's end runs into the next month).")
            .example("DATE(1970, 1, 2)", json!(86400))
            .example("DATE(2026, 12, 9)", json!(1_796_774_400))
            .native("formula_date"),
        now(),
        func("YEAR", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The year of a time. {T}")).example("YEAR(1796774400)", json!(2026)).native("formula_year"),
        func("MONTH", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The month (1–12) of a time. {T}")).example("MONTH(1796774400)", json!(12)).native("formula_month"),
        func("DAY", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The day of the month (1–31) of a time. {T}")).example("DAY(1796774400)", json!(9)).native("formula_day"),
        func("HOUR", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The hour (0–23) of a time. {T}")).example("HOUR(90061)", json!(1)).native("formula_hour"),
        func("MINUTE", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The minute (0–59) of a time. {T}")).example("MINUTE(90061)", json!(1)).native("formula_minute"),
        func("SECOND", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The second (0–59) of a time. {T}")).example("SECOND(90061)", json!(1)).native("formula_second"),
    ]
}

fn spans() -> Vec<Function> {
    const T: &str = "Times are epoch seconds (UTC).";
    vec![
        func("WEEKDAY", "date").param("time", Ty::Number).returns(Ty::Number).blank(BLANK)
            .describe(&format!("The day of the week, 1 = Monday … 7 = Sunday (ISO). {T}")).example("WEEKDAY(0)", json!(4)).native("formula_weekday"),
        func("START_OF_DAY", "date")
            .param("time", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe(&format!("Epoch seconds of midnight UTC on the calendar day of `time`. {T}"))
            .example("START_OF_DAY(86401)", json!(86_400))
            .example("START_OF_DAY(0)", json!(0))
            .native("formula_start_of_day"),
        func("DAYS_BETWEEN", "date")
            .param("start", Ty::Number)
            .param("end", Ty::Number)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe(&format!("Whole days from `start` to `end`, rounded down (negative when `end` is earlier). {T}"))
            .example("DAYS_BETWEEN(0, 172799)", json!(1))
            .native("formula_days_between"),
    ]
}

/// `NOW()`: the run's clock, `meta.now`.
fn now() -> Function {
    func("NOW", "date")
        .returns(Ty::Number)
        .blank("Never blank in a run.")
        .describe("The run's start time in epoch milliseconds (`meta.now`): the same value in every step of a run, also after the response; a simulation or test that gives `meta.now` runs at that time. Divide by 1000 for the date functions.")
        .example("NOW()", json!(1_796_774_400_000_i64))
        .example("DAYS_BETWEEN(DATE(2026, 12, 1), NOW() / 1000)", json!(8))
        .special(special::now, "meta.now")
}
