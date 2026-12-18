//! Module `formula`: node `formula` computes a value with a
//! spreadsheet-style formula, or a record with a formula set, for analysts
//! who do not write scripts. Formulas are translated once, at load time,
//! into a Rhai script (functions `formula_*` of this module's script
//! package); a wrong formula stops the revision from loading, with the
//! column of the mistake: `formula, column 14: IF needs 3 arguments, got 2`.
//!
//! The functions are one table (`registry/`): its type check, translation,
//! the generated docs (`docs/formula/functions.md`) and the catalog
//! (`docs/formula/catalog.json`) all read it. A bundle adds library
//! functions in `formulas/*.json` (`library.rs`). The language for authors:
//! `docs/formula/README.md`.

pub(crate) use decyra_calc::config;
pub use decyra_calc::coverage;
pub(crate) use decyra_calc::library;
#[cfg(feature = "native-units")]
mod native;
mod node;
pub(crate) use decyra_calc::program;
pub(crate) use decyra_calc::registry;
pub(crate) use decyra_calc::typed;

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use decyra_sdk::{Registry, Scripts, Table};
use rhai::{Dynamic, Scope};
use serde_json::{Value, json};

decyra_sdk::register!("formula", register);

/// The functions of the formula language (`decyra_calc::runtime`) in the
/// processor's one script engine.
struct Functions;

impl decyra_sdk::ScriptPackage for Functions {
    fn register(&self, engine: &mut rhai::Engine) {
        decyra_calc::runtime::register(engine);
    }
}

fn register(registry: &mut Registry) {
    registry.node(node::FormulaType);
    registry.script_package(Functions);
}

/// The time examples and `evaluate_on` run at (`meta.now`, epoch
/// milliseconds): 2026-12-09 00:00 UTC, so `NOW()` has a documented result.
const EXAMPLE_NOW: i64 = 1_796_774_400_000;

/// The value of a formula or a step configuration with the library of
/// `files`, on `event`; for examples, tests and measurements.
pub fn evaluate_on(
    step: &Value,
    files: &BTreeMap<String, String>,
    event: &Value,
) -> Result<Value, String> {
    evaluate_with(step, files, event, &HashMap::new())
}

/// As `evaluate_on`, with the bundle's scripts importable by name, so a
/// library function whose Rhai body imports one runs as in a revision.
fn evaluate_with(
    step: &Value,
    files: &BTreeMap<String, String>,
    event: &Value,
    libraries: &HashMap<String, String>,
) -> Result<Value, String> {
    let (source, types, depth) = decyra_calc::step_program(step, files)?;
    let mut scripts = Scripts::with_packages(Registry::linked().script_packages());
    scripts.set_libraries(libraries.clone());
    let ast = scripts.compile_with_depth(&source, depth)?;
    let mut scope = Scope::new();
    scope.push_constant_dynamic("event", Table::of(event));
    scope.push_constant_dynamic("meta", Table::of(&json!({"now": EXAMPLE_NOW})));
    scope.push_constant_dynamic("nodes", Dynamic::from_map(rhai::Map::new()));
    if !types.is_empty() {
        scope.push_dynamic(typed::VAR, Dynamic::from(types));
    }
    scripts.eval(&ast, &mut scope, Instant::now() + Duration::from_secs(5))
}

/// As `evaluate_on`, on an empty event.
pub fn evaluate(step: &Value, files: &BTreeMap<String, String>) -> Result<Value, String> {
    evaluate_on(step, files, &json!({}))
}

/// One example run as a test.
pub struct ExampleResult {
    pub function: String,
    pub formula: String,
    /// `None` when the formula gave the documented result.
    pub failure: Option<String>,
    /// How long the example ran, in milliseconds.
    pub duration_ms: f64,
}

/// The examples of the platform functions (`files` empty) or of the
/// library functions of `files`, each evaluated and compared.
pub fn examples(files: &BTreeMap<String, String>) -> Result<Vec<ExampleResult>, String> {
    library_examples(files, &HashMap::new())
}

/// As `examples`, with the bundle's scripts (`libraries`, by name) for the
/// Rhai bodies that import them.
pub fn library_examples<S: std::hash::BuildHasher>(
    files: &BTreeMap<String, String>,
    libraries: &HashMap<String, String, S>,
) -> Result<Vec<ExampleResult>, String> {
    let libraries: HashMap<String, String> = (libraries.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let library = decyra_calc::library_of(files)?;
    let functions: Vec<&registry::Function> = if files.is_empty() {
        registry::platform().iter().collect()
    } else {
        library.iter().collect()
    };
    let mut out = Vec::new();
    for f in functions {
        for e in &f.examples {
            let started = std::time::Instant::now();
            let got = evaluate_with(&json!(e.formula), files, &json!({}), &libraries);
            let failure = match got {
                Ok(value) if value == e.result => None,
                Ok(value) => Some(format!("expected {}, got {value}", e.result)),
                Err(why) => Some(why),
            };
            out.push(ExampleResult {
                function: f.name.clone(),
                formula: e.formula.clone(),
                failure,
                duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            });
        }
    }
    Ok(out)
}
