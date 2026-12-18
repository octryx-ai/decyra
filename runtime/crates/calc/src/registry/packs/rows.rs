//! Registry entries of profile fields as matrix rows. The functions are the
//! script functions of `decyra_values::rows` (`recent_rows`, `outcome_rows`,
//! `bucket_rows`), called by their names: one implementation for scripts and
//! formulas, registered on calc's engine and by module `profile`.

use serde_json::json;

use super::{Function, Ty, func};

const BLANK: &str =
    "A blank or malformed field gives an empty list; an entry of the wrong shape is left out.";

/// A `recent` field with two entries, newest first.
const RECENT: &str = "LIST(LIST(120, \"x2\", RECORD(\"size\", 7)), LIST(100, \"x1\", RECORD(\"size\", 50, \"status\", \"settled\")))";
const SPEC: &str = "RECORD(\"columns\", LIST(RECORD(\"name\", \"t\", \"type\", \"int\"), RECORD(\"name\", \"id\", \"type\", \"text\"), RECORD(\"name\", \"size\", \"type\", \"float\")))";

pub(super) fn functions() -> Vec<Function> {
    vec![
        func("RECENT_ROWS", "matrix")
            .param("field", Ty::Any)
            .param("columns", Ty::List)
            .returns(Ty::List)
            .blank(BLANK)
            .describe("The rows of a `recent` profile field for MATRIX: `[t, id, payload[c] for c in columns]` in the field's order (newest first); removed records (tombstones) are left out, a column the payload lacks is blank.")
            .example(&format!("RECENT_ROWS({RECENT}, LIST(\"status\", \"size\"))"), json!([[120, "x2", null, 7], [100, "x1", "settled", 50]]))
            .example(&format!("VALUE(MATRIX({SPEC}, RECENT_ROWS({RECENT}, LIST(\"size\"))), \"size\", 2)"), json!(50.0))
            .native("recent_rows"),
        func("OUTCOME_ROWS", "matrix")
            .param("field", Ty::Any)
            .returns(Ty::List)
            .blank(BLANK)
            .describe("The rows of an `outcomesByKey` profile field for MATRIX: `[key, first, last, count, per outcome first, last, count, then each attribute's value]`, the latest `last` first (on equal times the larger key).")
            .example("OUTCOME_ROWS(RECORD(\"a\", LIST(1, 5, 2), \"b\", LIST(2, 9, 1)))", json!([["b", 2, 9, 1], ["a", 1, 5, 2]]))
            .native("outcome_rows"),
        func("BUCKET_ROWS", "matrix")
            .param("field", Ty::Any)
            .returns(Ty::List)
            .blank(BLANK)
            .describe("The rows of a `bucketsByKey` profile field for MATRIX: `[bucket_start, key, n, sums…, per outcome n, sums…]`, the newest bucket first, within a bucket the larger key first (with `rowOrder: created` the row created last first; the creation time is no column).")
            .example("BUCKET_ROWS(RECORD(\"0\", RECORD(\"a\", LIST(1, 4)), \"60\", RECORD(\"a\", LIST(2, 3))))", json!([[60, "a", 2, 3], [0, "a", 1, 4]]))
            .native("bucket_rows"),
    ]
}
