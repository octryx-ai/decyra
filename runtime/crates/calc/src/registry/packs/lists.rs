//! Registry entries of the function packs: Sequences, joined lists and matrix lookups.

use serde_json::json;

use super::{BLANK, Function, M, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = lists_sequence();
    all.extend(lists_lookup());
    all
}

fn lists_sequence() -> Vec<Function> {
    vec![
        func("SEQUENCE", "lists")
            .param("count", Ty::Number)
            .optional("start", Ty::Number, "1")
            .optional("step", Ty::Number, "1")
            .returns(Ty::List)
            .blank(BLANK)
            .describe("A list of `count` numbers from `start` in steps of `step` (none for a count of 0 or less; at most 1,000,000). With REDUCE it repeats a step a number of times.")
            .example("SEQUENCE(3)", json!([1, 2, 3]))
            .example("SEQUENCE(3, 0, 5)", json!([0, 5, 10]))
            .native("formula_sequence"),
        func("CONCAT", "lists")
            .variadic("list", Ty::List)
            .returns(Ty::List)
            .blank("A blank list adds nothing; an argument that is not a list is an error naming its position.")
            .describe("One list of all items of the lists, in order.")
            .example("CONCAT(LIST(1, 2), LIST(), LIST(\"a\"))", json!([1, 2, "a"]))
            .example("CONCAT(BLANK(), LIST(LIST(1)))", json!([[1]]))
            .listed("formula_concat"),
        func("FLATTEN", "lists")
            .param("list", Ty::List)
            .returns(Ty::List)
            .blank("A blank list gives an empty list; blank items are kept.")
            .describe("A list whose items that are lists are replaced by their items (one level); other items stay as they are.")
            .example("FLATTEN(LIST(LIST(1, 2), 3, LIST(), LIST(LIST(4))))", json!([1, 2, 3, [4]]))
            .native("formula_flatten"),
    ]
}

fn lists_lookup() -> Vec<Function> {
    vec![
        func("LOOKUP", "matrix")
            .param("matrix", Ty::Matrix)
            .param("key_column", Ty::Text)
            .param("key", Ty::Any)
            .param("column", Ty::Text)
            .optional("default", Ty::Any, "()")
            .returns(Ty::Any)
            .blank("Blank `default` when it is not given.")
            .describe("The value of `column` in the first record whose `key_column` equals `key` (as FIND compares); `default` when there is none.")
            .example(&format!("LOOKUP({M}, \"k\", \"b\", \"n\")"), json!(3.0))
            .example(&format!("LOOKUP({M}, \"k\", \"z\", \"n\", -1)"), json!(-1))
            .native("formula_lookup"),
        func("EXISTS_IN", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("value", Ty::Any)
            .returns(Ty::Boolean)
            .blank("–")
            .describe("TRUE when a record's `column` equals `value` (as FIND compares).")
            .example(&format!("EXISTS_IN({M}, \"k\", \"a\")"), json!(true))
            .native("formula_exists_in"),
        func("COLUMN_VALUES", "matrix")
            .param("matrix", Ty::Any)
            .param("column", Ty::Text)
            .returns(Ty::List)
            .blank("A blank list gives an empty list; a record without the field gives a blank item.")
            .describe("The values of one column, record by record — of a matrix or of a list of records; for SUM, MAX, FILTER and the other list functions.")
            .example(&format!("SUM(COLUMN_VALUES({M}, \"n\"))"), json!(10.0))
            .example("COLUMN_VALUES(LIST(RECORD(\"id\", \"a\"), RECORD(\"x\", 1), RECORD(\"id\", \"b\")), \"id\")", json!(["a", null, "b"]))
            .native("formula_column_values"),
    ]
}
