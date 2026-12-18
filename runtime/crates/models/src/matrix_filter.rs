//! Block `matrix_filter`: conditions over the rows of a list (a history,
//! a matrix of earlier events) and aggregates of the rows that pass —
//! count, distinct, min, max, last, sums, mean, standard deviation,
//! z-score, joined text, the rows or their numbers
//! (`docs/concepts/classify.md`, «Matrix-Filter»).
//!
//! The model (a literal or a table reference) is compiled once per
//! content; an evaluation reads the used cells of every row once and runs
//! the filters in order (a later filter may read an earlier one's output,
//! or scan only the rows it selected).
//! The value is a record with one entry per output that is written.

mod cast;
mod cond;
mod config;
mod defaults;
mod grid;
mod lex;
mod names;
mod output;
mod plan;
pub mod query;
mod sum;
#[cfg(test)]
mod tests;
mod view;
mod where_;

pub use plan::Plan;
pub use query::{canonical, lower};
pub use view::view;

/// The model as it is read: lowered, then its own `defaults` filled in.
pub fn resolve(model: &serde_json::Value) -> crate::Fallible<serde_json::Value> {
    let lowered = lower(model)?;
    let mut object = lowered
        .as_object()
        .cloned()
        .ok_or("the model is not an object")?;
    defaults::apply(&mut object)?;
    Ok(serde_json::Value::Object(object))
}

/// The JSON schema of the model as written (for the reference page).
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(config::Model)).unwrap_or_default()
}
