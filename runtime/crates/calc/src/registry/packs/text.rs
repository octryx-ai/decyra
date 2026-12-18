//! Registry entries of the function packs: Text functions: parts, search, changes.

use serde_json::json;

use super::{BLANK, Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = text_parts();
    all.extend(text_positions());
    all.extend(text_search());
    all.extend(text_change());
    all.extend(text_cut());
    all
}

fn text_parts() -> Vec<Function> {
    vec![
        func("LEFT", "text")
            .param("text", Ty::Text)
            .param("count", Ty::Number)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The first `count` characters (all of them when the text is shorter; none for 0 or less).")
            .example("LEFT(\"Zürich\", 3)", json!("Zür"))
            .native("formula_left"),
        func("RIGHT", "text")
            .param("text", Ty::Text)
            .param("count", Ty::Number)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The last `count` characters.")
            .example("RIGHT(\"CH-8001\", 4)", json!("8001"))
            .native("formula_right"),
        func("MID", "text")
            .param("text", Ty::Text)
            .param("start", Ty::Number)
            .param("count", Ty::Number)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("`count` characters from character `start` (1 is the first; less than 1 counts as 1).")
            .example("MID(\"CH-8001\", 4, 2)", json!("80"))
            .native("formula_mid"),
        func("TRIM", "text")
            .param("text", Ty::Text)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The text without leading and trailing white space.")
            .example("TRIM(\"  a b \")", json!("a b"))
            .native("formula_trim"),
    ]
}

fn text_positions() -> Vec<Function> {
    vec![
        func("POSITION", "text")
            .param("text", Ty::Text)
            .param("part", Ty::Text)
            .optional("start", Ty::Number, "1")
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The character position (1 is the first) of `part` in the text, searching from `start`; 0 when it is not there. Case matters.")
            .example("POSITION(\"a-b-c\", \"-\")", json!(2))
            .example("POSITION(\"a-b-c\", \"-\", 3)", json!(4))
            .example("POSITION(\"abc\", \"x\")", json!(0))
            .native("formula_position"),
        func("INDEX_OF_ANY", "text")
            .param("text", Ty::Text)
            .param("chars", Ty::Text)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("The 1-based character position of the first character in `text` that appears in `chars`; 0 when none does.")
            .example("INDEX_OF_ANY(\"abc\", \"xc\")", json!(3))
            .example("INDEX_OF_ANY(\"grüezi\", \"ü\")", json!(3))
            .example("INDEX_OF_ANY(\"abc\", \"xyz\")", json!(0))
            .native("formula_index_of_any"),
    ]
}

fn text_search() -> Vec<Function> {
    vec![
        func("CONTAINS", "text")
            .param("text", Ty::Text)
            .param("part", Ty::Text)
            .returns(Ty::Boolean)
            .blank(BLANK)
            .describe("TRUE when the text contains `part`. Case matters.")
            .example("CONTAINS(\"gold ring\", \"gold\")", json!(true))
            .native("formula_contains"),
        func("STARTS_WITH", "text")
            .param("text", Ty::Text)
            .param("prefix", Ty::Text)
            .returns(Ty::Boolean)
            .blank(BLANK)
            .describe("TRUE when the text begins with `prefix`.")
            .example("STARTS_WITH(\"4000\", \"4\")", json!(true))
            .native("formula_starts_with"),
        func("ENDS_WITH", "text")
            .param("text", Ty::Text)
            .param("suffix", Ty::Text)
            .returns(Ty::Boolean)
            .blank(BLANK)
            .describe("TRUE when the text ends with `suffix`.")
            .example("ENDS_WITH(\"report.csv\", \".csv\")", json!(true))
            .native("formula_ends_with"),
    ]
}

/// Cutting at a known part: a prefix once, the rest from a marker on.
fn text_cut() -> Vec<Function> {
    vec![
        func("REMOVE_PREFIX_ONCE", "text")
            .param("text", Ty::Text)
            .param("prefix", Ty::Text)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The text without `prefix` at its start, removed once; otherwise the text unchanged. Case matters.")
            .example("REMOVE_PREFIX_ONCE(\"000041\", \"00\")", json!("0041"))
            .example("REMOVE_PREFIX_ONCE(\"+\", \"+\")", json!(""))
            .example("REMOVE_PREFIX_ONCE(\"41+2\", \"+\")", json!("41+2"))
            .example("REMOVE_PREFIX_ONCE(\"\", \"00\")", json!(""))
            .native("formula_remove_prefix_once"),
        func("SUFFIX_FROM", "text")
            .param("text", Ty::Text)
            .param("marker", Ty::Text)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The text from the first `marker` on, the marker included; the text unchanged when it has none. Case matters.")
            .example("SUFFIX_FROM(\"A@B@C\", \"@\")", json!("@B@C"))
            .example("SUFFIX_FROM(\"abc\", \".\")", json!("abc"))
            .example("SUFFIX_FROM(\"\", \".\")", json!(""))
            .native("formula_suffix_from"),
    ]
}

fn text_change() -> Vec<Function> {
    vec![
        func("SUBSTITUTE", "text")
            .param("text", Ty::Text)
            .param("old", Ty::Text)
            .param("new", Ty::Text)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The text with every occurrence of `old` replaced by `new` (an empty `old` changes nothing).")
            .example("SUBSTITUTE(\"a-b-c\", \"-\", \"\")", json!("abc"))
            .native("formula_substitute"),
        func("COUNT_OCCURRENCES", "text")
            .param("text", Ty::Text)
            .param("part", Ty::Text)
            .returns(Ty::Number)
            .blank(BLANK)
            .describe("How often `part` occurs in the text, without overlaps; 0 for an empty `part`.")
            .example("COUNT_OCCURRENCES(\"a;b;c\", \";\")", json!(2))
            .native("formula_count_occurrences"),
        func("SPLIT", "text")
            .param("text", Ty::Text)
            .param("separator", Ty::Text)
            .returns(Ty::List)
            .blank(BLANK)
            .describe("The parts of the text between the separators, as a list of text (empty parts included).")
            .example("SPLIT(\"a;b;;c\", \";\")", json!(["a", "b", "", "c"]))
            .native("formula_split"),
        func("TEXTJOIN", "text")
            .param("separator", Ty::Text)
            .param("list", Ty::List)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The items of the list joined with the separator; numbers and booleans as `&` writes them.")
            .example("TEXTJOIN(\" | \", LIST(\"a\", 2, TRUE))", json!("a | 2 | TRUE"))
            .native("formula_textjoin"),
    ]
}
