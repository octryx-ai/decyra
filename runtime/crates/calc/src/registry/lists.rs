//! Lambdas over lists and native matrix rows.

use serde_json::json;

use super::{Function, Ty, func};
use crate::{lambda, special};

const ITEMS: &str = "A blank list has no items. A matrix gives its rows as records by column name.";

pub(super) fn functions() -> Vec<Function> {
    let mut all = lambdas();
    all.extend(folds());
    all
}

fn lambdas() -> Vec<Function> {
    vec![
        func("LAMBDA", "lists")
            .param("name", Ty::Any)
            .variadic("body", Ty::Any)
            .shown("LAMBDA(name, …, body)")
            .blank("–")
            .describe("A function of its parameter names; only as an argument of MAP, FILTER, REDUCE and SCAN.")
            .example("MAP(LIST(1, 2), LAMBDA(x, x * 10))", json!([10, 20]))
            .special(special::lambda, "the loop variables of MAP, FILTER, REDUCE, SCAN"),
        func("MAP", "lists")
            .param("list", Ty::Any)
            .lambda("function", &["x"])
            .returns(Ty::List)
            .blank(ITEMS)
            .describe("The list of the function's value for each item.")
            .example("MAP(LIST(1, 2, 3), LAMBDA(x, x * x))", json!([1, 4, 9]))
            .special(lambda::map, "for x in items { r.push(body); }"),
        func("FILTER", "lists")
            .param("list", Ty::Any)
            .lambda("test", &["x"])
            .returns(Ty::List)
            .blank(ITEMS)
            .describe("The items for which the test is TRUE, in order.")
            .example("FILTER(LIST(1, 5, 8), LAMBDA(x, x > 3))", json!([5, 8]))
            .special(lambda::filter, "for x in items { if test { r.push(x); } }"),
    ]
}

fn folds() -> Vec<Function> {
    vec![
        func("REDUCE", "lists")
            .param("initial", Ty::Any)
            .param("list", Ty::Any)
            .lambda("next", &["acc", "x"])
            .optional("stop", Ty::Any, "()")
            .shown("REDUCE(initial, list, LAMBDA(acc, x, next), [LAMBDA(acc, stop)])")
            .blank(ITEMS)
            .describe("Folds the items: `acc` starts at `initial` and becomes `next` for each item. With a stop lambda the fold ends as soon as it is TRUE for the new `acc` (like `break`). `acc` may be any value, also a record holding a matrix.")
            .example("REDUCE(0, LIST(1, 2, 3), LAMBDA(acc, x, acc + x))", json!(6))
            .example("REDUCE(0, LIST(5, 5, 5), LAMBDA(a, x, a + x), LAMBDA(a, a >= 10))", json!(10))
            .special(lambda::reduce, "let acc = initial; for x in items { acc = next; if stop { break; } }"),
        func("SCAN", "lists")
            .param("initial", Ty::Any)
            .param("list", Ty::Any)
            .lambda("next", &["acc", "x"])
            .optional("stop", Ty::Any, "()")
            .shown("SCAN(initial, list, LAMBDA(acc, x, next), [LAMBDA(acc, stop)])")
            .returns(Ty::List)
            .blank(ITEMS)
            .describe("As REDUCE, but the list of every `acc` after each item.")
            .example("SCAN(0, LIST(1, 2, 3), LAMBDA(acc, x, acc + x))", json!([1, 3, 6]))
            .special(lambda::scan, "as REDUCE, pushing acc after each item"),
        func("COUNT", "lists")
            .param("value", Ty::Any)
            .returns(Ty::Number)
            .blank("0 for blank.")
            .describe("The items of a list, the fields of a record or the rows of a matrix; 1 for any other value.")
            .example("COUNT(LIST(1, 2, 3))", json!(3))
            .example("COUNT(FILTER(LIST(1, 5, 8), LAMBDA(x, x > 3)))", json!(2))
            .native("formula_count"),
    ]
}
