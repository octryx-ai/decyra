//! Names, records, lists and blocks.

use serde_json::json;

use super::{Function, Ty, func};
use crate::{bindings, special};

pub(super) fn functions() -> Vec<Function> {
    let mut all = names();
    all.extend(literals());
    all
}

fn names() -> Vec<Function> {
    vec![
        func("LET", "structure")
            .param("name", Ty::Any)
            .param("value", Ty::Any)
            .variadic("result", Ty::Any)
            .shown("LET(name, value, …, result)")
            .blank("Names may hold blank.")
            .describe("Names intermediate values: each value sees the names before it, the last argument is the result. A name bound again shadows the earlier one.")
            .example("LET(x, 2, y, x * 3, x + y)", json!(8))
            .example("LET(x, 1, x, x + 1, x)", json!(2))
            .special(bindings::let_, "{ let v_name = value; …; result }"),
        func("GET", "structure")
            .param("container", Ty::Any)
            .param("key", Ty::Any)
            .optional("default", Ty::Any, "()")
            .blank("A missing key, a blank container or a position outside a list gives `default` (blank when left out).")
            .describe("The field `key` of a record (text key), or the item at position `key` of a list (1 is the first). The key may be computed.")
            .example("GET(RECORD(\"a\", 1, \"b\", 2), \"b\")", json!(2))
            .example("GET(LIST(\"x\", \"y\"), 2)", json!("y"))
            .example("GET(RECORD(\"a\", 1), \"z\", 0)", json!(0))
            .native("formula_get"),
    ]
}

fn literals() -> Vec<Function> {
    vec![
        func("LIST", "structure")
            .rest("value", Ty::Any)
            .returns(Ty::List)
            .blank("Blank values are kept as items.")
            .describe("A list of the values.")
            .example("LIST(1, \"a\", TRUE)", json!([1, "a", true]))
            .example("LIST()", json!([]))
            .special(special::list, "[a, b, …]"),
        func("RECORD", "structure")
            .rest("name_value", Ty::Any)
            .shown("RECORD([name, value, …])")
            .returns(Ty::Record)
            .blank("Blank values are kept as fields (`null` in JSON).")
            .describe("A record of the fields; each name is a text literal.")
            .example("RECORD(\"a\", 1, \"b\", \"x\")", json!({"a": 1, "b": "x"}))
            .special(special::record, "#{\"a\": 1, …}"),
        func("BLOCK", "structure")
            .param("name", Ty::Text)
            .param("input", Ty::Any)
            .blank("What the block gives.")
            .describe("Runs a block the bundle declares for scripts (`blocks` of a `kind: Script`) on `input` and gives its value: native blocks (fuzzy, classify, matrix_filter …) and script units. `name` is a text literal.")
            .special(special::block, "run_block(\"name\", input)"),
    ]
}
