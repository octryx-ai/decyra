//! Blocks a bundle brings from outside the binary, e.g. WebAssembly plugins
//! (`kind: Plugin`). A provider loads them per revision; the registry of
//! that revision then knows them by their contracts like built-in blocks.

use std::sync::Arc;

use decyra_model::Bundle;
use decyra_model::contract::Contract;

use crate::module::NodeType;

/// A block a provider loaded: its contract and how a step of it compiles.
pub type ProvidedBlock = (Contract, Arc<dyn NodeType>);

pub trait BlockProvider: Send + Sync {
    /// What it provides, e.g. `plugin`.
    fn kind(&self) -> &'static str;

    /// The blocks `bundle` declares; an error refuses the revision.
    fn blocks(&self, bundle: &Bundle) -> Result<Vec<ProvidedBlock>, String>;

    /// Changes whenever `blocks` may load something else for the same
    /// bundle (e.g. a new approved version in a plugin folder), so a server
    /// rebuilds its revision without a new bundle. Cheap: asked on every
    /// reload check.
    fn fingerprint(&self) -> String {
        String::new()
    }
}
