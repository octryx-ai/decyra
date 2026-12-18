//! Core calculation values and optional adapters for the existing engine.

pub mod native;
pub use native::DecyraValue;

#[cfg(feature = "legacy-rhai")]
pub mod convert;
#[cfg(feature = "legacy-rhai")]
pub mod defaults;
#[cfg(feature = "legacy-rhai")]
pub mod ieee;
#[cfg(feature = "legacy-rhai")]
pub mod kept;
#[cfg(feature = "legacy-rhai")]
pub mod libraries;
#[cfg(feature = "legacy-rhai")]
pub mod loose;
#[cfg(feature = "legacy-rhai")]
pub mod matrix;
#[cfg(feature = "patterns")]
pub mod pattern;
pub mod ports;
#[cfg(feature = "legacy-rhai")]
pub mod rows;
#[cfg(feature = "legacy-rhai")]
pub mod table;
#[cfg(feature = "typed")]
pub mod typed;

#[cfg(feature = "legacy-rhai")]
pub use table::{Fields, Table, as_array, as_map};
