//! Declarative Decyra resources: loading a bundle directory into typed,
//! cross-checked specs. No I/O happens after loading.

pub mod block;
mod bundle;
pub mod contract;
pub mod data_file;
pub mod datasource;
mod diagnostic;
mod document;
pub mod entrypoint;
pub mod gate;
mod identity;
pub mod inflate;
pub mod listener;
pub mod listuse;
mod load;
pub mod metrics;
mod parse;
pub mod pipeline;
pub mod plugin;
pub mod pointer;
pub mod profile_schema;
pub mod reference;
pub mod schema;
pub mod script;
mod stamp;
pub mod steps;
pub mod testsuite;
mod validate;

pub use bundle::{Bundle, Resources};
pub use diagnostic::{Code, Diagnostic, LoadError, Position};
pub use document::{API_VERSION, Kind, Origin, Resource};
pub use load::{digest_dir, load_dir, load_dir_partly, load_dir_partly_with, load_dir_with};
pub use pointer::{Pointer, Resolve, pointers_dir};
pub use stamp::{Stamp, file_sizes, stamp_dir};
