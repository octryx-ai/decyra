//! Registry entries of the records pack: records with computed keys.

use serde_json::json;

use super::{Function, Ty, func};

const KEY: &str = "A key is text as TO_TEXT reads it; a blank key, or one that gives empty text (a list, a record), is an error.";

pub(super) fn functions() -> Vec<Function> {
    let mut all = build();
    all.extend(read());
    all
}

fn build() -> Vec<Function> {
    vec![
        func("FROM_ENTRIES", "structure")
            .param("entries", Ty::List)
            .returns(Ty::Record)
            .blank(&format!("A blank list gives an empty record. {KEY} The error names the entry's position."))
            .describe("A record of `[key, value]` pairs; the keys may be computed. A later pair with the same key wins.")
            .example("FROM_ENTRIES(LIST(LIST(\"a\", 1), LIST(\"b\", 2), LIST(\"a\", 3)))", json!({"a": 3, "b": 2}))
            .example("FROM_ENTRIES(LIST(LIST(7, TRUE), LIST(1.5, \"x\")))", json!({"1.5": "x", "7": true}))
            .native("formula_from_entries"),
        func("SET_FIELD", "structure")
            .param("record", Ty::Record)
            .param("key", Ty::Any)
            .param("value", Ty::Any)
            .returns(Ty::Record)
            .blank(&format!("A blank record is an empty one; a blank value is kept as a field. {KEY}"))
            .describe("A new record with the field `key` set to `value` (added or replaced); the key may be computed. With REDUCE it counts or sums per key.")
            .example("SET_FIELD(RECORD(\"a\", 1), \"h\" & 7, 2)", json!({"a": 1, "h7": 2}))
            .example("SET_FIELD(RECORD(\"a\", 1), \"a\", 5)", json!({"a": 5}))
            .native("formula_set_field"),
    ]
}

fn read() -> Vec<Function> {
    vec![
        func("ENTRIES", "structure")
            .param("record", Ty::Record)
            .returns(Ty::List)
            .blank("A blank record has no entries.")
            .describe(
                "The fields of a record as `[key, value]` pairs, in the record's order (by key).",
            )
            .example(
                "ENTRIES(RECORD(\"b\", 2, \"a\", 1))",
                json!([["a", 1], ["b", 2]]),
            )
            .native("formula_entries"),
        func("KEYS", "structure")
            .param("record", Ty::Record)
            .returns(Ty::List)
            .blank("A blank record has no keys.")
            .describe("The keys of a record, in the record's order (by key).")
            .example("KEYS(RECORD(\"b\", 2, \"a\", 1))", json!(["a", "b"]))
            .native("formula_keys"),
    ]
}
