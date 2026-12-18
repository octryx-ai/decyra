//! Module `model`: scoring with machine-learning models inside a pipeline.
//! Node `xgboost` evaluates `XGBoost` boosters (JSON or UBJSON) from the bundle natively
//! and bit-identically to `XGBoost` (see `xgboost.rs`): one booster, or an
//! ensemble (e.g. several seeds) whose predictions are averaged, or a package
//! (boosters, data and version as one artifact), or one of several pinned
//! variants per event (listed, or packages found by a glob) with a shadow
//! alongside. Node
//! `isolation_forest` scores with an exported scikit-learn isolation forest
//! (see `isolation.rs`).

mod discover;
mod document;
mod ensemble;
mod explain;
mod flat;
mod isolation;
mod isolation_node;
mod names;
mod outputs;
mod package;
mod saabas;
mod shap;
mod tree;
pub mod ubjson;
mod xgboost;
mod xgboost_node;

use decyra_sdk::Registry;

pub use isolation::Forest;
pub use xgboost::Booster;

decyra_sdk::register!("model", register);

fn register(registry: &mut Registry) {
    registry.node(xgboost_node::XgboostType);
    registry.node(isolation_node::ForestType);
}
