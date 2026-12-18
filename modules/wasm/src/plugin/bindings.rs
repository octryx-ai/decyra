//! Host side of the WIT world `decyra:plugin/plugin@1.0.0` (`wit/plugin/`,
//! a copy of the SDK's `wit/` at its tag).

#![allow(clippy::all, clippy::pedantic)]

wasmtime::component::bindgen!({ path: "wit/plugin", world: "plugin" });

pub(crate) use decyra::plugin::types::{Failure, Field, Node, ValueKind};
pub(crate) use exports::decyra::plugin::block::{Contract as WitContract, Port as WitPort};
