//! Registry entries of the function packs: Regular expressions.

use serde_json::json;

use super::{BLANK, Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    vec![
        func("REGEX_MATCH", "text")
            .param("text", Ty::Text)
            .param("pattern", Ty::Text)
            .returns(Ty::Boolean)
            .blank(BLANK)
            .describe("TRUE when the regular expression matches somewhere in the text (anchor with ^ and $ for the whole text). An invalid pattern is an error.")
            .example("REGEX_MATCH(\"CH-8001\", \"^[A-Z]{2}-[0-9]{4}$\")", json!(true))
            .native("formula_regex_match"),
        func("REGEX_EXTRACT", "text")
            .param("text", Ty::Text)
            .param("pattern", Ty::Text)
            .optional("group", Ty::Number, "0")
            .returns(Ty::Text)
            .blank("Blank text or pattern is an error; no match gives blank.")
            .describe("The first match of the regular expression, or its capture `group` (0 = the whole match); blank when nothing matches.")
            .example("REGEX_EXTRACT(\"Bahnhofstrasse 12a\", \"[0-9]+[a-z]?\")", json!("12a"))
            .example("REGEX_EXTRACT(\"id=42;x\", \"id=([0-9]+)\", 1)", json!("42"))
            .native("formula_regex_extract"),
        func("REGEX_REPLACE", "text")
            .param("text", Ty::Text)
            .param("pattern", Ty::Text)
            .param("replacement", Ty::Text)
            .returns(Ty::Text)
            .blank(BLANK)
            .describe("The text with every match replaced; `$1`, `$2` … in the replacement insert capture groups. Look-around (`(?<!…)`, `(?=…)`) and back-references work too; such a pattern runs on a backtracking engine with a bound (past one million steps the call fails).")
            .example("REGEX_REPLACE(\"a1b22\", \"[0-9]+\", \"#\")", json!("a#b#"))
            .example(r#"REGEX_REPLACE("a,b\,c", "(?<!\\),", ";")"#, json!(r"a;b\,c"))
            .example(r#"REGEX_REPLACE("12USD 30EUR", "([0-9]+)(?=EUR)", "<${1}>")"#, json!("12USD <30>EUR"))
            .native("formula_regex_replace"),
    ]
}
