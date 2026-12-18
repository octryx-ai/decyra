//! Block `fuzzy`: fuzzy rule bases evaluated natively — linguistic input
//! variables with membership functions, rules with AND / OR / NOT, one or
//! more chained rule bases, and defuzzification to one number per output
//! variable (`docs/concepts/fuzzy.md`).
//!
//! The model (a literal or a table reference) is compiled once per content
//! into a flat plan and shared; an evaluation reads the declared fields
//! from the `from` records (as Python's `float()`, missing as NaN), and
//! the value is a record with one number per output variable (for a
//! `degrees` output a record of its term degrees), plus `fired` (the
//! strongest rules with their degree) when asked for.

mod compile;
mod config;
mod defuzz;
mod eval;
mod order;
mod plan;
mod rule;
mod shape;
mod table;
mod term;
#[cfg(test)]
mod tests;
mod trace;
mod value;
mod vars;
mod view;

pub use plan::Plan;
pub use value::{Layout, TermData, inputs};
pub use view::view;

/// The JSON schema of the model as written (for the reference page).
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(config::Model)).unwrap_or_default()
}
