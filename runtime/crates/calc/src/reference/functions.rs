//! A library function, its parameters and examples.

use decyra_model::reference::{Section, key};

pub(crate) const FUNCTION: Section = Section {
    path: "functions",
    about: "One library function. Exactly one body: `formula`, `set` (with `outputs`), `block` or `rhai`.",
    example: "functions:\n  - name: DOUBLE\n    category: math\n    returns: number\n    blank: blank stays blank\n    params: [{name: x, type: number}]\n    description: Twice the number.\n    examples: [{formula: 'DOUBLE(2)', result: 4}]\n    formula: x * 2",
    keys: &[
        key(
            "name",
            "NAME",
            "— (required)",
            "The function's name (upper case).",
        )
        .eg("name: DOUBLE"),
        key(
            "category",
            "text",
            "library",
            "Its group in the function list.",
        )
        .eg("category: math"),
        key("params", "list", "—", "The parameters (see below).")
            .eg("params: [{name: x, type: number}]"),
        key("returns", "type", "any", "What it gives.").eg("returns: number"),
        key(
            "blank",
            "text",
            "—",
            "What it does with blank arguments, in words.",
        )
        .eg("blank: blank stays blank"),
        key("description", "text", "— (required)", "What it does.")
            .eg("description: Twice the number."),
        key(
            "examples",
            "list",
            "—",
            "Formulas with their result, evaluated by `decyra check`.",
        )
        .eg("examples: [{formula: 'DOUBLE(2)', result: 4}]"),
        key(
            "tests",
            "case or list",
            "—",
            "Saved cases that call it, as its evidence.",
        )
        .eg("tests: [cases-reference-record-0]"),
        key(
            "formula",
            "formula",
            "—",
            "Body: one formula over the parameters.",
        )
        .eg("formula: x * 2"),
        key(
            "set",
            "list of entries",
            "—",
            "Body: a formula set over the parameters; `outputs` names what it gives.",
        )
        .eg("set: [{y: x * 2}]"),
        key(
            "outputs",
            "list",
            "—",
            "With `set`: the names it gives (one: the value; several: a record).",
        )
        .eg("outputs: [y]"),
        key(
            "block",
            "name",
            "—",
            "Body: a block of the bundle, called with the parameters as its input.",
        )
        .eg("block: regions"),
        key("rhai", "code", "—", "Body: Rhai code over the parameters.").eg("rhai: x * 2"),
        key(
            "numbers",
            "`strict` or `nan`",
            "strict",
            "The mode of a formula body.",
        )
        .eg("numbers: nan"),
        key(
            "compare",
            "`strict` or `loose`",
            "strict",
            "The comparison mode of a formula body.",
        )
        .eg("compare: loose"),
        key(
            "divideByZero",
            "`error`, `nan` or `zero`",
            "error",
            "The value of `x / 0` in a formula body.",
        )
        .eg("divideByZero: zero"),
        key(
            "callerMode",
            "bool",
            "false",
            "The body runs in the mode of the step that calls it.",
        )
        .eg("callerMode: true"),
        key(
            "maxExprDepth",
            "number 2–256",
            "the revision's",
            "How deeply the body may nest.",
        )
        .eg("maxExprDepth: 64"),
    ],
};

pub(crate) const PARAM: Section = Section {
    path: "functions › params",
    about: "One parameter.",
    example: "params:\n  - {name: x, type: number}\n  - {name: digits, type: number, optional: true}",
    keys: &[
        key(
            "name",
            "name",
            "— (required)",
            "The parameter's name in the body.",
        )
        .eg("name: x"),
        key(
            "type",
            "type",
            "any",
            "`number`, `text`, `boolean`, `list`, `record`, `matrix`, `any`.",
        )
        .eg("type: number"),
        key("optional", "bool", "false", "May be left out (blank then).").eg("optional: true"),
    ],
};

pub(crate) const EXAMPLE: Section = Section {
    path: "functions › examples",
    about: "One example: evaluated by `decyra check`; a different result is a problem.",
    example: "examples:\n  - {formula: 'DOUBLE(2)', result: 4}",
    keys: &[
        key(
            "formula",
            "formula",
            "— (required)",
            "A call of the function.",
        )
        .eg("formula: 'DOUBLE(2)'"),
        key("result", "value", "— (required)", "What it gives.").eg("result: 4"),
    ],
};
