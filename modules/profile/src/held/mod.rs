//! Held contributions (`profile_pending_add`/`_take`, the overlay of
//! `profile_read`) on any state store. One contract, two layouts: a redis
//! datasource keeps its native layout (`redis.rs`, one script per call),
//! every other versioned, expiring store that can take keeps items of its
//! own (`store.rs`). Combining and merging the changes stays with the nodes.

mod redis;
mod store;
mod take;

use std::fmt::Write as _;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Instant;

use decyra_module_redis::RedisStore;
use decyra_sdk::{CompileCx, Connection, Encrypted, Simulation, StateError, async_trait};
use serde_json::Value;

pub use redis::RedisHeld;
pub use store::StoreHeld;

/// One entry to hold.
pub struct Hold<'a> {
    /// Adding the same id again replaces the entry.
    pub id: &'a str,
    /// When a sweep takes it, epoch seconds.
    pub due: f64,
    /// The due set it joins, e.g. one per tenant.
    pub due_set: &'a str,
    /// Lifetime of the entry and its items, renewed by every add.
    pub ttl: NonZeroU64,
    /// Per profile: its key (the overlay's) and its change.
    pub parts: &'a [(Value, Value)],
    /// All changes of the entry, put out again by take.
    pub changes: &'a Value,
    pub data: Option<&'a Value>,
}

/// Which entries to take.
pub enum Pick<'a> {
    /// Each entry leaves the due set it was added to.
    Ids(&'a [String]),
    /// Entries of due set `set` due by `at` (epoch seconds), earliest
    /// first, then by id.
    DueBy { set: &'a str, at: f64, limit: u32 },
}

/// A taken entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub id: String,
    pub changes: Value,
    pub data: Option<Value>,
}

/// The held changes of one profile key: (pending id, change).
pub type HeldChanges = Vec<(String, Value)>;

/// Where contributions are held until they are written for good.
#[async_trait]
pub trait HeldEntries: Send + Sync {
    /// Holds the entry: its change under each profile key, the entry and
    /// its due time.
    async fn hold(&self, entry: &Hold<'_>, deadline: Instant) -> Result<(), StateError>;

    /// Takes entries once each: of concurrent takers exactly one gets an
    /// entry; ids not held are left out.
    async fn take(&self, pick: &Pick<'_>, deadline: Instant) -> Result<Vec<Taken>, StateError>;

    /// The held changes of each profile key, in one round trip.
    async fn read(&self, keys: &[Value], deadline: Instant)
    -> Result<Vec<HeldChanges>, StateError>;
}

/// The held entries of datasource `name`: native on redis, otherwise on
/// its state store, which must keep versions, let items expire and take.
/// In a simulation always on the state store: the simulation keeps its
/// writes in memory there, and the native script would reach the server.
/// With encrypted values as well: the native script would store them plain.
pub fn holder(cx: &CompileCx, name: &str) -> Result<Arc<dyn HeldEntries>, String> {
    of(cx.connection(name)?, name)
}

/// `holder` for a connection.
pub fn of(connection: &Connection, name: &str) -> Result<Arc<dyn HeldEntries>, String> {
    let through_state =
        connection.native::<Simulation>().is_some() || connection.native::<Encrypted>().is_some();
    if let Some(server) = connection.native::<RedisStore>().filter(|_| !through_state) {
        return Ok(Arc::new(RedisHeld::new(server)));
    }
    let store = (connection.state.clone())
        .ok_or_else(|| format!("Datasource '{name}' does not offer state operations"))?;
    let caps = store.capabilities();
    if !(caps.versioned && caps.expiring && caps.partial_update && store.takes()) {
        return Err(format!(
            "Datasource '{name}' cannot hold contributions: it needs versions, expiry \
             (DynamoDB: versionField and expiryField), partial updates and take"
        ));
    }
    Ok(Arc::new(StoreHeld::new(store)))
}

/// The field of a pending id in a stored map: ids are any text, fields
/// only letters and digits (paths of `update`, attribute names).
fn field(id: &str) -> String {
    let mut out = String::with_capacity(1 + 2 * id.len());
    out.push('i');
    for byte in id.bytes() {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The pending id of a field written by `field`.
fn id_of(field: &str) -> Option<String> {
    let hex = field.strip_prefix('i')?;
    let bytes: Option<Vec<u8>> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}
