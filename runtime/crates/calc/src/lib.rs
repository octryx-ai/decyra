//! Formula syntax and native execution with optional compatibility adapters.

mod arithmetic;
pub mod bind;
pub mod catalogue;
pub mod config;
mod dates;
pub mod depth;
mod formatting;
pub mod lexer;
pub mod mode;
pub mod names;
pub mod native;
pub mod parser;
mod profile_shape;
pub mod set;
pub mod typed;

#[cfg(feature = "legacy-rhai")]
mod api;
#[cfg(feature = "legacy-rhai")]
pub mod bindings;
#[cfg(feature = "legacy-rhai")]
pub mod coverage;
#[cfg(feature = "legacy-rhai")]
pub mod delegate;
#[cfg(feature = "legacy-rhai")]
pub mod docs;
#[cfg(feature = "legacy-rhai")]
pub mod engine;
#[cfg(feature = "legacy-rhai")]
pub mod explain;
#[cfg(feature = "legacy-rhai")]
pub mod functions;
#[cfg(feature = "legacy-rhai")]
pub mod lambda;
#[cfg(feature = "legacy-rhai")]
pub mod library;
#[cfg(feature = "legacy-rhai")]
pub mod library_set;
#[cfg(feature = "legacy-rhai")]
pub mod loops;
#[cfg(feature = "legacy-rhai")]
pub mod matrices;
#[cfg(feature = "legacy-rhai")]
pub mod model_types;
#[cfg(feature = "legacy-rhai")]
pub mod numbers;
#[cfg(feature = "legacy-rhai")]
pub mod operators;
#[cfg(feature = "legacy-rhai")]
pub mod packs;
#[cfg(feature = "legacy-rhai")]
pub mod pretty;
#[cfg(feature = "legacy-rhai")]
pub mod program;
#[cfg(feature = "legacy-rhai")]
pub mod redundant;
#[cfg(feature = "legacy-rhai")]
pub mod reference;
#[cfg(feature = "legacy-rhai")]
pub mod registry;
#[cfg(feature = "legacy-rhai")]
pub mod roots;
#[cfg(feature = "legacy-rhai")]
pub mod runtime;
#[cfg(feature = "legacy-rhai")]
pub mod special;
#[cfg(feature = "legacy-rhai")]
pub mod standalone;
#[cfg(feature = "legacy-rhai")]
pub mod translate;
#[cfg(feature = "legacy-rhai")]
pub mod untyped;
#[cfg(feature = "legacy-rhai")]
pub mod usage;
#[cfg(feature = "legacy-rhai")]
pub mod values;

#[cfg(feature = "legacy-rhai")]
pub use api::*;
#[cfg(feature = "legacy-rhai")]
pub use engine::Calc;
/// Where the authoring form writes the `functions:` of its library files.
const COMPILED: &str = "decyra-compiled/formulas/";

/// Whether a bundle file is a formula library: JSON or YAML under
/// `formulas/` (or compiled from the authoring form).
pub fn is_library(path: &str) -> bool {
    let data = std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || decyra_model::data_file::is_yaml(path);
    (path.starts_with("formulas/") || path.starts_with(COMPILED)) && data
}
#[cfg(feature = "legacy-rhai")]
pub use pretty::{one_line, pretty};
#[cfg(feature = "legacy-rhai")]
pub use standalone::{Compiled, EXAMPLE_NOW, Program};

/// Parses a configuration strictly, with the failing field path in the
/// error (a number or boolean may be given as text).
#[cfg(feature = "legacy-rhai")]
pub fn parse_config<T: serde::de::DeserializeOwned>(
    config: &serde_json::Map<String, serde_json::Value>,
) -> Result<T, String> {
    decyra_values::typed::parse(serde_json::Value::Object(config.clone()))
}

#[cfg(not(feature = "legacy-rhai"))]
pub use native::help::catalog;
