//! The authoring form of a solution: `server.yaml`, streams (`input`,
//! `pipeline.processors`, `output`) and a library of versioned
//! `processor_resources`. It compiles to today's bundle — the runtime does
//! not change — and describes each stream as a tree for flow charts
//! (`model`). Concept: `docs/concepts/authoring-form.md`.

mod blocks;
mod closed;
mod compile;
mod emit;
mod expand;
mod fields;
mod functions;
mod held;
mod include;
mod inline;
mod input;
mod input_names;
mod library;
mod library_blocks;
mod listener;
mod map_step;
mod model;
mod names;
mod out_server;
mod out_stream;
mod overview;
mod procs;
mod producers;
mod profile_blocks;
mod profile_choice;
mod profile_script;
mod profile_types;
mod profiles;
mod project;
mod reads;
pub mod reference;
mod resource_use;
mod role;
mod script_flow;
mod script_modules;
mod script_scan;
mod server;
pub(crate) mod set_entries;
mod shared;
mod source;
mod steps;
mod stream;
mod suites;
mod tables;
mod time_script;
mod time_unit;
mod tree;
mod type_catalogs;
mod unused;

pub use closed::{compile_unit, is_unit};
pub use compile::{Compiled, compile, formula_texts, write};
pub use emit::{Lines, OUT_DIR};
pub use model::stream_model;
pub use overview::overview;
pub use set_entries::FormulaText;
pub use shared::shared_folders;
pub use source::{SERVER_FILE, Src, Within, is_authoring};
