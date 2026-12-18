//! Decyra module SDK: the contracts between the core and modules, and the
//! Rhai language core (scripts, `${…}` templates, evaluation scope).
//! A module depends on this crate only.

pub mod at_end;
mod cache;
mod calls;
pub mod checksum;
mod cipher;
mod compile;
mod connect_cx;
mod connection;
mod digest;
pub mod dns;
pub mod document;
pub mod drain;
mod eval;
mod event;
pub mod fieldmap;
mod generations;
#[cfg(feature = "grain")]
mod grain;
pub mod hits;
pub mod late;
mod log;
mod memo;
mod module;
pub mod ops;
mod path;
mod placeholder;
mod provider;
mod queue;
mod recover;
mod registry;
mod resolutions;
pub mod scripts;
pub mod signed;
mod state;
mod template;
pub mod variants;

pub use async_trait::async_trait;
pub use cache::{CachedCopy, RecordCache};
pub use calls::{Callable, MAX_SCRIPT_BLOCK_DEPTH, ScriptUnit};
pub use cipher::Cipher;
pub use compile::{BlockPorts, CompileCx, parse_config, schema_of};
pub use connection::{Connection, Connections, Encrypted, Simulation};
/// The block contract (`decyra_model::contract`), for module and plugin authors.
pub use decyra_model::datasource::EncryptionAlgorithm;
pub use decyra_model::{contract, data_file, profile_schema};
pub use decyra_values::{defaults, loose, matrix, pattern, rows};
pub(crate) use decyra_values::{libraries, ports};
pub mod random;
pub(crate) use decyra_values::{ieee, kept, table, typed};
pub use digest::{sha256_hex, sha256_hex_of};
pub use eval::Eval;
pub use event::{Event, Mode, Response, RunResult};
pub use generations::{Generation, Generations, generation_epoch};
pub use ieee::{py_format, py_json_text, py_json_value, py_repr};
#[doc(hidden)]
pub use inventory;
pub use log::{MAX_LOG_BYTES, script_log_counts};
pub use memo::Memo;
pub use module::{
    Authorizer, BlockBody, BlockRuntime, ChangeCheck, Config, ConnectCx, DatasourceType, FieldType,
    HttpRoute, Node, NodeType, OutputsCx, Runner, ScriptPackage, Trigger, TriggerCx, TriggerType,
    Variable,
};
pub use path::Path;
pub use placeholder::{fill_placeholders, has_placeholders};
pub use ports::Ports;
pub use provider::{BlockProvider, ProvidedBlock};
pub use queue::{Envelope, Publisher};
pub use registry::{Registration, Registry};
pub use scripts::{ScriptLimits, Scripts, scope, set_script_limits};
#[cfg(feature = "conformance")]
pub use state::conformance;
pub use state::{
    Condition, Corrupt, ENCRYPTED_FIELD, EncryptedStore, Encryption, KeyResult, Record, Stamp,
    StateError, StateStore, Step, StoreCapabilities, WriteOutcome, apply_steps, holds, lease_value,
    modify, planned_update, strict,
};
pub use table::{Fields, Table, as_array, as_map};
pub use template::{Template, referenced_nodes};

/// Paths below this prefix belong to the processor (health, metrics, run).
pub const RESERVED_PREFIX: &str = "/_decyra";
