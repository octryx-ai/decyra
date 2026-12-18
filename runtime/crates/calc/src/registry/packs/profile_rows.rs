//! Registry entries of `PROFILE_ROWS` and `PROFILE_TABLES`: stored profile
//! fields as tables in the column order of a layout (data).

use serde_json::json;

use super::{Function, Ty, func};

/// A `recent` field: `[time, id, payload]` entries, newest first.
const RECENT: &str = "LIST(LIST(250000, \"t2\", RECORD(\"amount\", 7)), LIST(120000, \"t1\", RECORD(\"amount\", 50, \"mcc\", \"5411\")))";
const RECENT_LAYOUT: &str = "RECORD(\"rows\", \"recent\", \"timeUnit\", 100000, \"columns\", LIST(RECORD(\"name\", \"Timestamp\", \"from\", \"time\"), \"amount\", \"mcc\", RECORD(\"name\", \"TrxId\", \"from\", \"id\")))";
/// An `outcomesByKey` field: per key `[first, last, count, per outcome first, last, count, attributes]`.
const OUTCOMES: &str =
    "RECORD(\"a|~|8001\", LIST(100000, 300000, 2, 100000, 300000, 2, LIST(LIST(1, \"Zurich\"))))";
const OUTCOMES_LAYOUT: &str = "RECORD(\"rows\", \"outcomesByKey\", \"timeUnit\", 100000, \"keySeparator\", \"|~|\", \"outcomes\", LIST(\"Success\"), \"attributes\", LIST(\"City\"), \"columns\", LIST(RECORD(\"name\", \"Line\", \"from\", \"key.1\"), RECORD(\"name\", \"PostCode\", \"from\", \"key.2\", \"as\", \"number\"), \"City\", RECORD(\"name\", \"LastUse\", \"from\", \"last\"), RECORD(\"name\", \"CountSuccess\", \"from\", \"Success.count\")))";

pub(super) fn functions() -> Vec<Function> {
    vec![
        func("PROFILE_ROWS", "profiles")
            .param("field", Ty::Any)
            .param("layout", Ty::Record)
            .returns(Ty::List)
            .blank("A blank field gives an empty list. A time column of a blank value is 0, a count 0; another missing value (also a missing part of `key.N`) stays blank.")
            .describe("A stored profile field as rows in the column order of `layout`: `rows` (recent, outcomesByKey, bucketsByKey, counters; stored: the rows as they are, no columns), `timeUnit`, `keySeparator`, `outcomes` and `attributes` (stored order), `sums` (per bucket) and `columns`, each a stored name or `{name, from, as}`. `from`: time, id, key, key.N, first, last, count, <Outcome>.first|last|count, bucket, n, sum.N, <Outcome>.n, <Outcome>.sum.N, value; times are TRUNC(COALESCE(x, 0) / timeUnit), counts COALESCE(x, 0), `as: number` is TO_NUM.")
            .example(&format!("PROFILE_ROWS({RECENT}, {RECENT_LAYOUT})"), json!([[2.0, 7, null, "t2"], [1.0, 50, "5411", "t1"]]))
            .example(&format!("PROFILE_ROWS({OUTCOMES}, {OUTCOMES_LAYOUT})"), json!([["a", 8001.0, "Zurich", 3.0, 2]]))
            .example("PROFILE_ROWS(RECORD(\"7\", 3), RECORD(\"rows\", \"counters\", \"columns\", LIST(RECORD(\"name\", \"Hour\", \"from\", \"key\", \"as\", \"number\"), RECORD(\"name\", \"Count\", \"from\", \"value\"))))", json!([[7.0, 3]]))
            .native("formula_profile_rows"),
        func("PROFILE_TABLES", "profiles")
            .param("value", Ty::Any)
            .param("layouts", Ty::Record)
            .returns(Ty::Record)
            .blank("A blank value gives every table empty.")
            .describe("The tables of a stored profile value: `{<table>: rows}` for each field `layouts` names (`{<field>: {table, …a PROFILE_ROWS layout}}`; without `table` the field's name).")
            .example(&format!("PROFILE_TABLES(RECORD(\"hist\", {RECENT}), RECORD(\"hist\", RECORD(\"table\", \"M_HIST\", \"rows\", \"recent\", \"timeUnit\", 100000, \"columns\", LIST(RECORD(\"name\", \"Timestamp\", \"from\", \"time\"), \"amount\"))))"), json!({"M_HIST": [[2.0, 7], [1.0, 50]]}))
            .native("formula_profile_tables"),
    ]
}
