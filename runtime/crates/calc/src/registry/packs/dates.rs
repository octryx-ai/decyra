//! Registry entries of times as text and back: `FORMAT_DATE`, `PARSE_DATE`.

use serde_json::json;

use super::{Function, Ty, func};

const LETTERS: &str = "Pattern letters as Java's `DateTimeFormatter`: `y` (or `u`) year (`yy` its last two digits), \
    `M` month, `d` day, `H` hour, `m` minute, `s` second, `S` fraction of the second (as many digits as letters), \
    `x`/`X` offset (`xx` +0100, `xxx` +01:00; `X` also `Z` for zero); `'…'` literal text (`''` a quote), `[…]` an \
    optional part; other letters are errors, other characters stand for themselves.";

pub(super) fn functions() -> Vec<Function> {
    vec![
        func("FORMAT_DATE", "dates")
            .param("time", Ty::Number)
            .param("pattern", Ty::Text)
            .returns(Ty::Text)
            .blank("A blank time gives blank.")
            .describe(&format!("Epoch seconds (with a fraction, to the microsecond) as text in `UTC`. {LETTERS}"))
            .example("FORMAT_DATE(1796799770, \"yyyy-MM-dd HH:mm:ss\")", json!("2026-12-09 07:02:50"))
            .example("FORMAT_DATE(1796799770.005, \"yyyy-MM-dd HH:mm:ss.SSS\")", json!("2026-12-09 07:02:50.005"))
            .example("FORMAT_DATE(-1, \"yyyyMMddHHmmss\")", json!("19691231235959"))
            .example("FORMAT_DATE(1814313600, \"yyyy-MM-dd'T'HH:mm:ss\")", json!("2027-06-30T00:00:00"))
            .native("formula_format_date"),
        func("PARSE_DATE", "dates")
            .param("text", Ty::Text)
            .param("pattern", Ty::Text)
            .optional("resolve", Ty::Text, "\"strict\"")
            .returns(Ty::Number)
            .blank("A blank text, a text that does not match (also an offset past ±18:00 or with 60 minutes, more than nine fraction digits, the year 0), or (with `strict`) a date or time that does not exist (30 February, 24:00) gives blank.")
            .describe(&format!("The epoch seconds a text stands for in the pattern (`UTC` unless it has an offset; a fraction from `S`). `iso`: `yyyy-MM-dd`, then `T` and a space each optional, `HH:mm:ss`, an optional fraction, an optional `Z` or `±HH[:]MM`. Missing fields: the first month and day, midnight. Fields out of range, as `java.time`'s resolver styles: `strict` (the default) gives blank; `smart` takes a day 29–31 past the month's end as its last day and `24:00:00` as the next midnight, anything else out of range blank; `lenient` rolls everything over (month 13, day 32, hour 25, minute 60). {LETTERS}"))
            .example("PARSE_DATE(\"2026-12-09 07:02:50\", \"yyyy-MM-dd HH:mm:ss[ xxx]\")", json!(1_796_799_770))
            .example("PARSE_DATE(\"2026-12-09 02:02:50 -05:00\", \"yyyy-MM-dd HH:mm:ss[ xxx]\")", json!(1_796_799_770))
            .example("PARSE_DATE(\"2026-12-09T08:02:50+01:00\", \"iso\")", json!(1_796_799_770))
            .example("PARSE_DATE(\"2026-12-09T07:02:50.5Z\", \"iso\")", json!(1_796_799_770.5))
            .example("PARSE_DATE(\"2026-02-30 00:00:00\", \"yyyy-MM-dd HH:mm:ss\")", json!(null))
            .example("PARSE_DATE(\"2026-02-30 00:00:00\", \"yyyy-MM-dd HH:mm:ss\", \"smart\")", json!(1_772_236_800))
            .example("PARSE_DATE(\"2026-02-30 00:00:00\", \"yyyy-MM-dd HH:mm:ss\", \"lenient\")", json!(1_772_409_600))
            .native("formula_parse_date"),
    ]
}
