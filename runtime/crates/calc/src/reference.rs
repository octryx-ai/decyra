//! The reference pages of formula sets and library functions
//! (`docs/reference/formula-sets.md`, `library-functions.md`): the keys a
//! formula step, a set's entries, its types and a library function take.
//! Tests keep the tables equal to the settings the loader reads.

use decyra_model::reference::page;

mod forms;
mod functions;
mod sets;

use forms::{BLOCK, CATALOGUES, EACH, TYPES};
use functions::{EXAMPLE, FUNCTION, PARAM};
use sets::{ENTRIES, LOOP, SCOPE, SETTINGS};

const SOURCE: &str = "crates/calc/src/reference.rs";
const REGENERATE: &str =
    "DECYRA_WRITE_DOCS=1 cargo test -p decyra-module-formula --test it reference";

/// The pages: (file below `docs/reference/`, text).
pub fn pages() -> Vec<(&'static str, String)> {
    let sets = page(
        "Formula sets",
        "A formula set computes names from the stream, one entry after the other (list form) or each after what it \
         reads (map form); its record of outputs goes into the stream. Written under `formula_sets:` of a library or \
         in a step (`formula: [entries]`). The formulas themselves: [../formula/functions.md](../formula/functions.md).",
        (SOURCE, REGENERATE),
        &[
            &SETTINGS,
            &ENTRIES,
            &LOOP,
            &SCOPE,
            &EACH,
            &BLOCK,
            &TYPES,
            &CATALOGUES,
        ],
    );
    let functions = page(
        "Library functions",
        "Functions of a library (`functions:`), called in formulas like the platform's. A function has a \
         description, typed parameters, examples that are checked, and one body: a formula, a formula set, a block or \
         Rhai.",
        (SOURCE, REGENERATE),
        &[&FUNCTION, &PARAM, &EXAMPLE],
    );
    vec![
        ("formula-sets.md", sets),
        ("library-functions.md", functions),
    ]
}

#[cfg(test)]
mod tests {
    /// The settings table lists exactly the keys a formula step takes.
    #[test]
    fn the_settings_match_the_formula_step() {
        let schema = schemars::schema_for!(crate::config::FormulaConfig);
        let value = serde_json::to_value(&schema).unwrap_or_default();
        let mut taken: Vec<String> = value["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect();
        let mut page: Vec<String> = super::SETTINGS
            .names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        taken.sort_unstable();
        page.sort_unstable();
        assert_eq!(page, taken);
    }
}
