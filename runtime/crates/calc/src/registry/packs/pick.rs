//! Registry entries of rows and records picked by value: `FIRST_WHERE`,
//! `ROWS_WHERE`, `FIRST`, `LAST`, `COMPACT`, `WITHOUT_KEYS`, `KEEP_KEYS`.

use serde_json::json;

use super::{Function, Ty, func};

const ROWS: &str = "LIST(RECORD(\"kind\", \"card\", \"id\", \"7\"), RECORD(\"kind\", \"ip\", \"id\", \"1\"), RECORD(\"kind\", \"card\", \"id\", \"9\"))";

pub(super) fn functions() -> Vec<Function> {
    let mut all = rows();
    all.extend(records());
    all
}

fn rows() -> Vec<Function> {
    vec![
        func("FIRST_WHERE", "lists")
            .param("rows", Ty::Any)
            .variadic("field_value", Ty::Any)
            .returns(Ty::Any)
            .blank("Blank rows or no match give blank. A row without the field matches only a blank value; a field of another kind than the value (text and number) does not match.")
            .describe("The first row (a record of a list, or a matrix row) whose every named field equals its value: `FIRST_WHERE(rows, field, value, [field, value] …)`.")
            .example(&format!("GET(FIRST_WHERE({ROWS}, \"kind\", \"card\"), \"id\")"), json!("7"))
            .example(&format!("FIRST_WHERE({ROWS}, \"kind\", \"card\", \"id\", \"9\")"), json!({"id": "9", "kind": "card"}))
            .example(&format!("ISBLANK(FIRST_WHERE({ROWS}, \"kind\", \"merchant\"))"), json!(true))
            .listed("formula_first_where"),
        func("ROWS_WHERE", "lists")
            .param("rows", Ty::Any)
            .param("field", Ty::Text)
            .param("op", Ty::Text)
            .optional("value", Ty::Any, "()")
            .returns(Ty::List)
            .blank("Blank rows give an empty list. `eq`/`ne` and the order ops compare as `=` and `<` do, values of different kinds do not match (no error); `contains`, `beginsWith`, `endsWith` read the field as text (a blank field never matches); `blank`/`notBlank` take no value.")
            .describe("The rows whose `field` satisfies `op` against `value`, in order. `op`: eq, ne, lt, le, gt, ge, in, notIn (value a list), contains, beginsWith, endsWith, blank, notBlank.")
            .example(&format!("COUNT(ROWS_WHERE({ROWS}, \"kind\", \"eq\", \"card\"))"), json!(2))
            .example(&format!("ROWS_WHERE({ROWS}, \"id\", \"in\", LIST(\"1\", \"2\"))"), json!([{"id": "1", "kind": "ip"}]))
            .example("ROWS_WHERE(LIST(RECORD(\"p\", \"buffer:a\"), RECORD(\"p\", \"x\")), \"p\", \"beginsWith\", \"buffer:\")", json!([{"p": "buffer:a"}]))
            .native("formula_rows_where"),
        func("FIRST", "lists")
            .param("list", Ty::Any)
            .returns(Ty::Any)
            .blank("Blank for a blank or empty list, and for a value that is no list.")
            .describe("The first item of a list (or the first row of a matrix).")
            .example("FIRST(LIST(\"a\", \"b\"))", json!("a"))
            .example("ISBLANK(FIRST(LIST()))", json!(true))
            .native("formula_first"),
        func("LAST", "lists")
            .param("list", Ty::Any)
            .returns(Ty::Any)
            .blank("Blank for a blank or empty list, and for a value that is no list.")
            .describe("The last item of a list (or the last row of a matrix).")
            .example("LAST(LIST(\"a\", \"b\"))", json!("b"))
            .example("ISBLANK(LAST(RECORD(\"a\", 1)))", json!(true))
            .native("formula_last"),
    ]
}

fn records() -> Vec<Function> {
    vec![
        func("COMPACT", "structure")
            .param("value", Ty::Any)
            .optional("drop_empty", Ty::Boolean, "false")
            .returns(Ty::Any)
            .blank("Blank gives an empty record. Without `drop_empty` only blank goes (\"\", 0, FALSE and empty lists stay); with it also empty lists and records.")
            .describe("A record without its blank fields, or a list without its blank items.")
            .example("COMPACT(RECORD(\"a\", 1, \"b\", BLANK(), \"c\", \"\"))", json!({"a": 1, "c": ""}))
            .example("COMPACT(RECORD(\"hist\", LIST(), \"fraud\", LIST(1)), TRUE)", json!({"fraud": [1]}))
            .example("COMPACT(LIST(\"x\", BLANK(), \"y\"))", json!(["x", "y"]))
            .native("formula_compact_value"),
        func("WITHOUT_KEYS", "structure")
            .param("record", Ty::Any)
            .variadic("key", Ty::Any)
            .returns(Ty::Record)
            .blank("A blank record gives an empty record; blank keys are ignored; a key the record lacks changes nothing.")
            .describe("The record without the named fields. A key is a text (`*` any characters, `?` one) or a list of texts.")
            .example("WITHOUT_KEYS(RECORD(\"a\", 1, \"buffer\", 2), \"buffer\")", json!({"a": 1}))
            .example("WITHOUT_KEYS(RECORD(\"_x\", 1, \"_y\", 2, \"z\", 3), \"_*\")", json!({"z": 3}))
            .example("WITHOUT_KEYS(RECORD(\"a\", 1, \"b\", 2, \"c\", 3), LIST(\"a\", \"c\"))", json!({"b": 2}))
            .listed("formula_without_keys"),
        func("KEEP_KEYS", "structure")
            .param("record", Ty::Any)
            .variadic("key", Ty::Any)
            .returns(Ty::Record)
            .blank("A blank record gives an empty record; blank keys are ignored; a key the record lacks adds nothing.")
            .describe("The record with only the named fields (as the `keep` of a `map` step). A key is a text (`*` any characters, `?` one) or a list of texts. The fields keep the record's order.")
            .example("KEEP_KEYS(RECORD(\"a\", 1, \"b\", 2, \"c\", 3), \"a\", \"c\")", json!({"a": 1, "c": 3}))
            .example("KEEP_KEYS(RECORD(\"_x\", 1, \"_y\", 2, \"z\", 3), \"_*\")", json!({"_x": 1, "_y": 2}))
            .example("KEEP_KEYS(RECORD(\"a\", 1), LIST(\"a\", \"missing\"))", json!({"a": 1}))
            .listed("formula_keep_keys"),
    ]
}
