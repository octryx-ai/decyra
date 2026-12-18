//! A formula set's settings, entries, loops and scopes.

use decyra_model::reference::{Section, key};

pub(crate) const SETTINGS: Section = Section {
    path: "formula set",
    about: "The settings of a formula set (in `formula_sets:` or a `formula` step).",
    example: "formula_sets:\n  score:\n    compare: loose\n    types: {use: shared, include: types.yaml}\n    set:\n      - total: stream.amount * 2\n      - large: total > 100\n    outputs: [total, large]",
    keys: &[
        key("formula", "formula", "—", "One formula instead of a set; the step's value is its value.").eg("formula: ROUND(event.amount * 1.1, 2)"),
        key("set", "list or map", "—", "The entries (list form: in order, a name may be assigned again) or name → formula (map form).").eg("set: [{a: '1'}, {b: a + 1}]"),
        key("outputs", "list", "every name", "The names that form the record.").eg("outputs: [score, level]"),
        key("local", "list", "—", "Names that are only helpers: every other name forms the record.").eg("local: [tmp]"),
        key("keepBlank", "bool", "false", "The record keeps a blank name (as null) instead of leaving it out.").eg("keepBlank: true"),
        key("types", "map", "—", "Declared types (see below); a value is stored in its type on every assignment.").eg("types: {int: [count], text: [label]}"),
        key("availableTypes", "map", "—", "Types for names the set uses but does not declare (a catalogue's).").eg("availableTypes: {amount: {type: float}}"),
        key("typeCatalogs", "list of files", "—", "Bundle files with type catalogues, in order (written by the compiler for `use`).").eg("typeCatalogs: [decyra-compiled/type-catalogs/shared.json]"),
        key("numbers", "`strict` or `nan`", "strict", "`nan`: blank in arithmetic is NaN; NaN and ±inf are values.").eg("numbers: nan"),
        key("compare", "`strict` or `loose`", "strict", "`loose`: booleans as 1 and 0, texts read as numbers where they are.").eg("compare: loose"),
        key("divideByZero", "`error`, `nan` or `zero`", "error (nan with `numbers: nan`)", "The value of `x / 0`.").eg("divideByZero: zero"),
        key("maxExprDepth", "number 2–256", "the revision's", "How deeply one expression may nest (raises, never lowers).").eg("maxExprDepth: 128"),
        key("bind", "map name → step", "—", "Steps the formulas read under another name, so one set serves several steps.").eg("bind: {request_in: card_in}"),
        key("bindOptional", "list", "—", "Names of `bind` that may stay unread.").eg("bindOptional: [stream]"),
        key("unit", "text", "—", "The closed unit a step belongs to; the compiler sets it so the step sees that unit's own functions. Not written by hand.").eg("unit: common/library/calc/shop-risk"),
    ],
};

pub(crate) const ENTRIES: Section = Section {
    path: "formula set › entries",
    about: "The entries of a set in list form, each a one-key map, in order.",
    example: "set:\n  - limit: 10\n  - label: {text: \"n/a\"}\n  - total: stream.amount * 2\n  - if: total > 100\n    then: [level: '\"high\"']\n    else: [level: '\"low\"']\n  - stopIf: level = \"low\"\n  - block: regions",
    keys: &[
        key("<name>", "formula", "—", "Assigns the formula's value to the name.").eg("total: stream.amount * 2"),
        key("<name>", "number, bool or {text}", "—", "A constant: a YAML number, `true`/`false`, or a text written as `{text: …}`.").eg("label: {text: \"n/a\"}"),
        key("if", "condition", "—", "With `then` (and `elif`, `else`): the entries of the branch that holds.").eg("if: total > 100"),
        key("each", "map", "—", "A template expanded at load, once per row (see below).").eg("each: {for: k, in: [a, b], set: [{'n_{k}': '0'}]}"),
        key("loop", "map", "—", "Entries run once per pass (see below).").eg("loop: {times: 3, index: i, set: […]}"),
        key("scope", "map", "—", "Entries with names of their own (see below).").eg("scope: {name: u15, local: auto, set: […]}"),
        key("block", "name", "—", "A model block bound by names: its inputs are the set's names of the same name, its results assigned to them (see below).").eg("block: regions"),
        key("stopIf", "condition", "—", "Ends the set: later entries keep their values from before.").eg("stopIf: amount = 0"),
        key("exitIf", "condition", "—", "In a `scope`: skips the rest of the scope.").eg("exitIf: NOT(active)"),
        key("skip", "condition", "—", "In a `loop`: ends this pass.").eg("skip: row.Timestamp >= Timestamp"),
        key("stop", "condition", "—", "In a `loop`: ends the loop.").eg("stop: pairs >= 4"),
    ],
};

pub(crate) const LOOP: Section = Section {
    path: "formula set › loop",
    about: "The entries under `set` run once per pass; every name they assign is a name of the set and keeps its \
            value from pass to pass.",
    example: "- loop:\n    rows: M_Merch_Hist\n    index: pos\n    set:\n      - skip: row.Timestamp >= Timestamp\n      - countSuccess: countSuccess + IF(row.SCA_Status = \"Y\", 1, 0)",
    keys: &[
        key("times", "formula", "—", "Passes: a number.")
            .eg("times: RECORD_COUNT(M_Card_Hist_tmp)"),
        key(
            "rows",
            "formula",
            "—",
            "One pass per row of a table; the row is `row` (or `as`), read by its columns.",
        )
        .eg("rows: M_Merch_Hist"),
        key(
            "over",
            "formula",
            "—",
            "One pass per item of a list, with `as`.",
        )
        .eg("over: words"),
        key(
            "as",
            "name",
            "row (with `rows`)",
            "The name of the row or item.",
        )
        .eg("as: word"),
        key(
            "index",
            "name",
            "—",
            "A name that holds the pass number from 1 (with `times`, `rows`).",
        )
        .eg("index: i"),
        key(
            "set",
            "list of entries",
            "— (required)",
            "The entries of a pass.",
        )
        .eg("set: [{i: i + 1}]"),
    ],
};

pub(crate) const SCOPE: Section = Section {
    path: "formula set › scope",
    about: "Entries with names of their own, e.g. one unit of a large set: a local name `x` is `x_<name>` in the set.",
    example: "- scope:\n    name: u15\n    local: auto\n    set:\n      - i: '0'\n      - isProductive: stream.mode = \"P\"",
    keys: &[
        key("name", "name", "— (required)", "The suffix of its local names.").eg("name: u15"),
        key("types", "map", "—", "Typed local names (as the set's `types`).").eg("types: {int: [i]}"),
        key("local", "list or `auto`", "—", "Untyped local names; `auto`: every name the scope assigns that nothing outside it mentions.").eg("local: auto"),
        key("bind", "map name → name", "—", "Names of the set it reads and writes under another name.").eg("bind: {rules: M_RulesEx}"),
        key("set", "list of entries", "— (required)", "Its entries.").eg("set: [{i: i + 1}]"),
    ],
};
