//! Module `onnx`: the block `onnx` runs an ONNX model (an MLP, a GRU or
//! LSTM over a profile's recent events, a small transformer) on pipeline
//! values.
//!
//! - Each model input is declared with element type and shape and filled
//!   from a value: a number, a list, a record's fields, or a list as a
//!   fixed-length sequence with its mask and item count (`feed.rs`); a
//!   reference may name a list position (`profile.0.value`, `value.rs`).
//! - The declarations are checked against the model when the bundle loads;
//!   the model is parsed, optimised and planned once and shared by every
//!   revision with the same bytes (`model.rs`).
//! - The model comes from a file, a model package (`format: onnx`, with
//!   SHA-256 and signature, as the the producer model import writes it) or one
//!   of several variants, picked per event like `xgboost`'s, with a shadow
//!   alongside (`source.rs`, `load.rs`, `signature.rs`).
//! - A call builds the tensors, runs the plan on the calling thread and
//!   puts the named outputs into the step's value (`call.rs`).
//!
//! The runtime is tract (pure Rust, no native library, no thread pool).

mod call;
mod config;
mod feed;
mod fill;
mod load;
mod model;
mod node;
mod read;
mod signature;
mod source;
mod value;

use decyra_sdk::Registry;

pub use model::held as models_held;

decyra_sdk::register!("onnx", register);

fn register(registry: &mut Registry) {
    registry.node(node::OnnxType);
}
