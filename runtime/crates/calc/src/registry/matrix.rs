//! Native matrices (`docs/concepts/formula-speed.md` §2) as pure
//! functions: a change gives a new matrix (rows shared until changed). In a
//! formula set, `m: F(m, …)` on a matrix variable changes it in place.

use serde_json::json;

use super::{Function, Ty, func};

/// A one-column matrix with the rows 7 and 3, for the examples (`@`).
const M: &str = "MATRIX(RECORD(\"columns\", LIST(RECORD(\"name\", \"n\", \"type\", \"int\"))), LIST(LIST(7), LIST(3)))";

fn ex(template: &str) -> String {
    template.replace('@', M)
}

pub(super) fn functions() -> Vec<Function> {
    let mut all = reads();
    all.extend(finds());
    all.extend(counts());
    all.extend(writes());
    all.extend(row_edits());
    all.extend(merges());
    all.extend(deletes());
    all
}

fn reads() -> Vec<Function> {
    vec![
        func("MATRIX", "matrix")
            .param("spec", Ty::Any)
            .optional("rows", Ty::Any, "()")
            .returns(Ty::Matrix)
            .blank("Blank rows give an empty matrix.")
            .describe("A matrix of a column table (`columns`, `maxRows`, `insert`, …) and rows (lists by column position), stored in the column types. A table from a `data` step is compiled once per revision.")
            .example(&ex("RECORD_COUNT(@)"), json!(2.0))
            .native("matrix"),
        func("VALUE", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("record", Ty::Any)
            .blank("Outside the rows the column's default.")
            .describe("The cell of `column` in record number `record` (1 is the first row).")
            .example(&ex("VALUE(@, \"n\", 2)"), json!(3.0))
            .example(&ex("VALUE(@, \"n\", 9)"), json!(0.0))
            .native("formula_value"),
    ]
}

fn finds() -> Vec<Function> {
    vec![
        func("FIND", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("value", Ty::Any)
            .returns(Ty::Number)
            .blank("Compares loosely (`loose_eq`).")
            .describe(
                "The record number of the first row whose cell equals `value`; 0 when none does.",
            )
            .example(&ex("FIND(@, \"n\", 3)"), json!(2.0))
            .example(&ex("FIND(@, \"n\", 5)"), json!(0.0))
            .native("formula_find"),
        func("FIND_FROM", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("value", Ty::Any)
            .param("start", Ty::Number)
            .returns(Ty::Number)
            .blank("Compares loosely (`loose_eq`).")
            .describe("As FIND, from record number `start` on.")
            .example(&ex("FIND_FROM(@, \"n\", 7, 2)"), json!(0.0))
            .native("formula_find_from"),
        func("RECORD_COUNT", "matrix")
            .param("matrix", Ty::Matrix)
            .returns(Ty::Number)
            .blank("–")
            .describe("The number of rows.")
            .example(&ex("RECORD_COUNT(@)"), json!(2.0))
            .native("formula_record_count"),
    ]
}

fn counts() -> Vec<Function> {
    vec![
        func("MATRIX_COUNT", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("value", Ty::Any)
            .returns(Ty::Number)
            .blank("Compares loosely (`loose_eq`).")
            .describe("The number of rows whose `column` equals `value`.")
            .example(&ex("MATRIX_COUNT(@, \"n\", 7)"), json!(1.0))
            .native("formula_matrix_count"),
        func("HAS_RECORD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("record", Ty::Any)
            .returns(Ty::Boolean)
            .blank("Outside 1..=RECORD_COUNT gives FALSE.")
            .describe("TRUE when record number `record` exists.")
            .example(&ex("HAS_RECORD(@, 2)"), json!(true))
            .example(&ex("HAS_RECORD(@, 9)"), json!(false))
            .native("formula_has_record"),
        func("COUNT_PATTERN", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("pattern", Ty::Text)
            .optional("case_insensitive", Ty::Boolean, "false")
            .returns(Ty::Number)
            .blank("–")
            .describe("The number of rows whose `column` matches wildcard `pattern` (`*` any characters, `?` one character).")
            .example("COUNT_PATTERN(MATRIX(RECORD(\"columns\", LIST(RECORD(\"name\", \"t\", \"type\", \"text\"))), LIST(LIST(\"ab\"), LIST(\"xb\"))), \"t\", \"a*\")", json!(1.0))
            .native("formula_count_pattern"),
    ]
}

fn writes() -> Vec<Function> {
    vec![
        func("INSERT_RECORD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("values", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Missing cells are the column defaults.")
            .describe("A new matrix with a row inserted in the order of `column` (the spec's `insert` and `ties`), cut to `maxRows`.")
            .example(&ex("VALUE(INSERT_RECORD(@, \"n\", LIST(5)), \"n\", 2)"), json!(5.0))
            .native("formula_insert_record")
            .in_place("insert_record"),
        func("APPEND_RECORD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("values", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Missing cells are the column defaults.")
            .describe("A new matrix with a row appended unless it is full.")
            .example(&ex("VALUE(APPEND_RECORD(@, LIST(1)), \"n\", 3)"), json!(1.0))
            .native("formula_append_record")
            .in_place("append_record"),
        func("SET", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("record", Ty::Any)
            .param("value", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Outside the rows nothing changes.")
            .describe("A new matrix with one cell set (stored in the column type).")
            .example(&ex("VALUE(SET(@, \"n\", 1, 9.7), \"n\", 1)"), json!(9.0))
            .native("formula_set")
            .in_place("set"),
    ]
}

fn row_edits() -> Vec<Function> {
    vec![
        func("MATRIX_ADD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("record", Ty::Any)
            .param("delta", Ty::Number)
            .returns(Ty::Matrix)
            .blank("Outside the rows or on an empty cell nothing changes.")
            .describe("A new matrix with `delta` added to one cell (stored in the column type).")
            .example(&ex("VALUE(MATRIX_ADD(@, \"n\", 1, 2), \"n\", 1)"), json!(9.0))
            .native("formula_matrix_add")
            .in_place("add_cell"),
        func("SET_RECORD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("record", Ty::Any)
            .param("values", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Missing cells are the column defaults.")
            .describe("A new matrix with record number `record` replaced by `values`, or appended when `record` equals `RECORD_COUNT + 1`.")
            .example(&ex("VALUE(SET_RECORD(@, 1, LIST(4)), \"n\", 1)"), json!(4.0))
            .native("formula_set_record")
            .in_place("set_record_or_append"),
        func("INSERT_RECORD_AT", "matrix")
            .param("matrix", Ty::Matrix)
            .param("record", Ty::Any)
            .param("values", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Missing cells are the column defaults.")
            .describe("A new matrix with `values` inserted at 1-based position `record` (1..=RECORD_COUNT + 1), cut to `maxRows`.")
            .example(&ex("VALUE(INSERT_RECORD_AT(@, 1, LIST(4)), \"n\", 1)"), json!(4.0))
            .native("formula_insert_record_at")
            .in_place("insert_at"),
    ]
}

fn merges() -> Vec<Function> {
    vec![
        func("REMOVE_RECORD", "matrix")
            .param("matrix", Ty::Matrix)
            .param("record", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Outside the rows nothing changes.")
            .describe("A new matrix without record number `record`.")
            .example(&ex("RECORD_COUNT(REMOVE_RECORD(@, 1))"), json!(1.0))
            .native("formula_remove_record")
            .in_place("remove_record"),
        func("APPEND_MATRIX", "matrix")
            .param("matrix", Ty::Matrix)
            .param("other", Ty::Matrix)
            .returns(Ty::Matrix)
            .blank("–")
            .describe("A new matrix with the rows of `other` appended (stored by position) until it is full.")
            .example(&ex("RECORD_COUNT(APPEND_MATRIX(@, @))"), json!(4.0))
            .native("formula_append_matrix")
            .in_place("append_matrix"),
        func("INSERT_MATRIX", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("other", Ty::Matrix)
            .returns(Ty::Matrix)
            .blank("–")
            .describe("A new matrix with each row of `other` inserted as INSERT_RECORD does.")
            .example(&ex("VALUE(INSERT_MATRIX(@, \"n\", @), \"n\", 1)"), json!(7.0))
            .native("formula_insert_matrix")
            .in_place("insert_matrix"),
    ]
}

fn deletes() -> Vec<Function> {
    vec![
        func("REMOVE_RECORDS_FROM", "matrix")
            .param("matrix", Ty::Matrix)
            .param("record", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Outside the rows nothing changes.")
            .describe("A new matrix without records from record number `record` onward.")
            .example(&ex("RECORD_COUNT(REMOVE_RECORDS_FROM(@, 2))"), json!(1.0))
            .native("formula_remove_records_from")
            .in_place("remove_from"),
        func("REMOVE_WHERE", "matrix")
            .param("matrix", Ty::Matrix)
            .param("column", Ty::Text)
            .param("op", Ty::Text)
            .param("value", Ty::Any)
            .returns(Ty::Matrix)
            .blank("Compares loosely (`lt`, `le`, `gt`, `ge`, `eq`, `ne`).")
            .describe("A new matrix without rows whose `column` satisfies `op` against `value`.")
            .example(
                &ex("RECORD_COUNT(REMOVE_WHERE(@, \"n\", \"lt\", 5))"),
                json!(1.0),
            )
            .native("formula_remove_where")
            .in_place("remove_where"),
        func("CLEAR_MATRIX", "matrix")
            .param("matrix", Ty::Matrix)
            .returns(Ty::Matrix)
            .blank("–")
            .describe("A new empty matrix with the same column specification.")
            .example(&ex("RECORD_COUNT(CLEAR_MATRIX(@))"), json!(0.0))
            .native("formula_clear_matrix")
            .in_place("clear"),
    ]
}
