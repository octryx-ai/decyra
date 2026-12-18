//! The Decyra processor: serves the entrypoints of one bundle, runs queue
//! triggers and hot-reloads the bundle when its content changes.

pub mod admin;
mod answer;
pub mod artifacts;
pub mod authoring;
mod cached;
mod catalog;
pub mod cli;
pub mod compact;
#[cfg(feature = "model")]
mod compact_ubjson;
mod connect;
mod contract;
mod dispatch;
pub mod encryption;
mod entry_case;
mod families;
mod fields;
mod figures;
#[cfg(feature = "formula")]
pub mod fmt;
mod formulas;
mod given;
pub mod glossary;
pub mod graph;
mod http;
#[cfg(feature = "lists")]
pub mod listener;
pub mod lists;
mod metrics;
mod modules;
mod names;
pub mod node_buckets;
mod node_cpu;
mod node_labels;
mod openapi;
pub mod plugin_sync;
mod plugins;
mod pool;
pub mod process;
pub mod pull;
pub mod read_only;
mod record;
pub mod reference_pages;
mod revision;
mod runtime;
mod script_logs;
mod secrets;
mod serve;
mod settings;
mod simulate;
mod slow;
mod sources;
pub mod state_stores;
pub mod stats;
mod step_trace;
mod target;
pub mod telemetry;
pub mod test_report;
pub mod test_select;
pub mod test_update;
mod test_uses;
mod testing;
mod timing;
pub mod trace_diff;
mod traced_run;
mod traffic;
pub mod workbench;

pub use http::router;
pub use node_buckets::Resolution as NodeResolution;
pub use runtime::Runtime;
pub use settings::{Settings, configure_dependencies, tokio_runtime};
pub use testing::CaseResult;
