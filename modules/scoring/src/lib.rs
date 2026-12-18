//! Module `scoring`: built-in blocks for scoring pipelines, native and
//! typed (Zielbild §3, layer 2; `docs/concepts/scoring-blocks.md`). They
//! compute what scoring flows repeat; the step configuration wires them,
//! small formulas stay in script steps.
//!
//! - `vector`: named numbers from records in a declared order (a feature
//!   row, a model's inputs), optionally rounded to float32.
//! - `rarity`: how unusual an observation is in its context, `-ln p` of a
//!   back-off probability over count tables.
//! - `deviation`: how far values lie from their reference distribution:
//!   knot tables (ECDF), tail tables, robust or standard scores, with
//!   summaries (mean, top-k mean, reconstruction error).
//! - `fusion`: group reductions (max, mean, sum) of scores, their tails and
//!   summaries (mean of the available, top-k, max).
//! - `format`: many values at once in the text or number form another
//!   system expects (float32 with 9 digits, Python's `repr`, `g6`).
//! - `json_text`: a record's values as one JSON object text, as Python's
//!   `json.dumps` writes it.
//! - `fields`: many fields of records read by path and normalized in one
//!   step (trim, case, cut, defaults, joins, hashes, numbers, dates).
//! - `profile_stats`: many profile aggregates in one step (known, window
//!   sums, distinct counts, rates, seconds since, ages, z-scores, pair
//!   lookups, counts), computed by the profile module's script functions.
//! - `classify`: category tables (exact values, wildcards, numeric
//!   ranges) mapping input values to a name, index or number.
//! - `matrix_filter`: conditions over the rows of a list (a history) and
//!   aggregates of the rows that pass (count, sum, min, mean, …).
//! - `fuzzy`: fuzzy rule bases (membership functions, rules, chained
//!   bases, defuzzification), compiled once into a flat plan.
//! - `map`: a map from another with maps merged over it and fields
//!   copied, renamed, set, defaulted and dropped (the stream map as data).
//!
//! Tables come from bundle files, read once per content and shared by
//! every pipeline and revision that names the same bytes (`tables.rs`).
//! One step may serve several variants (e.g. tenants with their own
//! tables): `variants` lists them, `{variant}` in a path stands for each,
//! and the input `variant` picks one per event. NaN and ±inf pass between
//! the blocks unchanged (`Node::run_value`).

use decyra_sdk::Registry;

mod catalogues;
pub mod classify;
mod common;
mod counts;
mod deviation;
mod fields;
mod format;
mod fusion;
pub mod fuzzy;
mod json;
mod json_text;
mod kern;
mod map;
pub mod matrix_filter;
mod ports;
mod profile_stats;
mod rarity;
use decyra_models::read;
mod stats;
mod tables;
mod vector;

decyra_sdk::register!("scoring", register);

fn register(registry: &mut Registry) {
    registry.node(vector::VectorType);
    registry.node(rarity::RarityType);
    registry.node(deviation::DeviationType);
    registry.node(fusion::FusionType);
    registry.node(format::FormatType);
    registry.node(json_text::JsonTextType);
    registry.node(fields::FieldsType);
    registry.node(profile_stats::ProfileStatsType);
    registry.node(fuzzy::FuzzyType);
    registry.node(classify::ClassifyType);
    registry.node(matrix_filter::MatrixFilterType);
    registry.node(map::MapType);
}
