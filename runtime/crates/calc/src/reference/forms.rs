//! Templates, block entries, types and type catalogues of a formula set.

use decyra_model::reference::{Section, key};

pub(crate) const EACH: Section = Section {
    path: "formula set › each",
    about: "A template expanded at load: for every row, `{var}` (or `{var.field}`) in names and formulas is replaced \
            by the row's value.",
    example: "- each:\n    for: k\n    in: [card, merchant]\n    set:\n      - 'count_{k}': COUNT(rows_{k})",
    keys: &[
        key("for", "name", "— (required)", "The row variable.").eg("for: k"),
        key(
            "in",
            "list, map or file",
            "— (required)",
            "The rows: a list, a map (`{var.key}`, `{var.value}`) or a bundle file with a pointer.",
        )
        .eg("in: kinds.yaml#/kinds"),
        key("set", "entries", "— (required)", "The template's entries.")
            .eg("set: [{'n_{k}': '0'}]"),
    ],
};

pub(crate) const BLOCK: Section = Section {
    path: "formula set › block entry",
    about: "A model block (`classify`, `matrix_filter`, `fuzzy`) bound by names. A result the model types (a \
            classifier's categories, a matrix filter output's type, a fuzzy output's `type`) takes that type for its \
            name, below the set's own declaration; so do `spread` names and the tables `row` and `rows` give. A \
            declaration of only the matrix behaviour (`{type: matrix, spec: {insert: …}}`, no `columns`) takes the \
            columns from the block.",
    example: "- block: regions\n  with: {COUNTRY: stream.country}\n  into: {risk_level: risk}",
    keys: &[
        key("block", "name", "— (required)", "The block of the bundle.").eg("block: regions"),
        key(
            "with",
            "map field → formula",
            "—",
            "An input field that is not the set's name of the same name.",
        )
        .eg("with: {COUNTRY: stream.country}"),
        key(
            "into",
            "map name → result",
            "—",
            "A result under another name.",
        )
        .eg("into: {risk_level: risk}"),
        key(
            "as",
            "name",
            "—",
            "The whole result under one name; then only the results `into` names are assigned.",
        )
        .eg("as: regions_result"),
        key(
            "spread",
            "list of results",
            "—",
            "A record result as one name per field, `<result>_<field>`; each of the type the model gives every field.",
        )
        .eg("spread: [level]"),
        key(
            "row",
            "map name → result",
            "—",
            "A record result as one row `[[f1, …, fn]]` in the block's order; typed by the model, a table with a column per field (named as the field).",
        )
        .eg("row: {levels: level}"),
        key(
            "rows",
            "map name → {of, columns}",
            "—",
            "A list result `of` as rows `[[…], …]`, one column per item field in `columns`: a path (`data.id`; the column is named by its last part) or `{column: path}`. Typed by the model, a table with those columns and at most as many rows as the result holds items.",
        )
        .eg("rows: {fired_rows: {of: fired, columns: [term, {value: degree}, data.id]}}"),
    ],
};

pub(crate) const TYPES: Section = Section {
    path: "formula set › types",
    about: "A declared type: a value is stored in it on every assignment; an unassigned name has its default. \
            Written per name, as `<type>: [names]`, or as a group with `names` (and templates with `for`/`in`).",
    example: "types:\n  int: [count]\n  level: {type: category, categories: [low, high], default: low}\n  amounts: {type: float, min: 0, names: [a, b]}",
    keys: &[
        key(
            "type",
            "`int`, `float`, `text`, `bool`, `category`, `matrix`",
            "— (required)",
            "The kind.",
        )
        .eg("type: int"),
        key(
            "min",
            "number",
            "—",
            "Lower bound (values below are raised to it).",
        )
        .eg("min: 0"),
        key("max", "number", "—", "Upper bound.").eg("max: 100"),
        key(
            "round",
            "`truncate`, `halfUp`, `halfEven`",
            "truncate (int)",
            "How an `int` rounds.",
        )
        .eg("round: halfUp"),
        key(
            "categories",
            "list",
            "—",
            "The values of a `category`, in order.",
        )
        .eg("categories: [low, high]"),
        key(
            "default",
            "value",
            "the kind's (0, \"\", false, the first category)",
            "The value of an unassigned name.",
        )
        .eg("default: low"),
        key(
            "spec",
            "map",
            "—",
            "The column table of a `matrix` (`columns`, `maxRows`, …).",
        )
        .eg("spec: {columns: [{name: id, type: text}]}"),
        key(
            "names",
            "list",
            "—",
            "A group: every name that has this type.",
        )
        .eg("names: [a, b]"),
        key(
            "for",
            "name",
            "—",
            "A group's row variable for name templates.",
        )
        .eg("for: k"),
        key("in", "list or map", "—", "A group's rows.").eg("in: [card, merchant]"),
    ],
};

pub(crate) const CATALOGUES: Section = Section {
    path: "type catalogues",
    about: "Types declared once per library (`type_catalogs:`) and used by name: in a set's `types: {use: …}` and in \
            a matrix filter model's `types: {use: …}`. A set's own declaration wins over the catalogue's.",
    example: "type_catalogs:\n  shared:\n    amount: {type: float, min: 0}\n    count: {type: int}\nformula_sets:\n  score:\n    types: {use: shared}",
    keys: &[
        key(
            "use",
            "name or list",
            "—",
            "The catalogues whose entries type the names the set uses.",
        )
        .eg("use: shared"),
        key(
            "include",
            "file or list",
            "—",
            "Files with more type declarations of the set.",
        )
        .eg("include: [types.yaml]"),
    ],
};
