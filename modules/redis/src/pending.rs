//! Pending contributions: changes held until they are written for good
//! (nodes `profile_pending_add`/`profile_pending_take`, the overlay of
//! `profile_read`). Only the Redis side; combining and merging is the
//! profile module's. Layout below the datasource's `keyPrefix`:
//! - `<key>` per profile (chosen by the bundle): hash, field = pending id,
//!   value = that entry's change of the profile (JSON);
//! - `pending:entry:<id>`: hash with `changes` (JSON list), `keys` (the
//!   profile hashes, JSON), `dueSet` (its due set) and optional `data`;
//! - `pending:due` (or a due set the bundle names, e.g. per tenant): sorted
//!   set of ids scored by their due time (epoch s).
//!
//! Hashes and entries expire `ttl` after the last add of the entry.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::LazyLock;
use std::time::Instant;

use decyra_sdk::StateError;
use redis::Script;

use crate::store::{RedisStore, within};

/// Below the key prefix: entry `ENTRY<id>`, default due set `DUE`.
pub const ENTRY: &str = "pending:entry:";
pub const DUE: &str = "pending:due";

/// KEYS: due set, entry, then the profile hashes. ARGV: id, due, ttl,
/// changes, keys (JSON), data (or ''), then one change per profile hash.
/// An entry added again first leaves the hashes and due set of its
/// earlier add.
static ADD: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"#!lua
local id, ttl = ARGV[1], ARGV[3]
local old = redis.call('HMGET', KEYS[2], 'keys', 'dueSet')
if old[1] then
  for _, key in ipairs(cjson.decode(old[1])) do redis.call('HDEL', key, id) end
end
if old[2] and old[2] ~= KEYS[1] then redis.call('ZREM', old[2], id) end
for i = 3, #KEYS do
  redis.call('HSET', KEYS[i], id, ARGV[i + 4])
  redis.call('EXPIRE', KEYS[i], ttl)
end
redis.call('DEL', KEYS[2])
redis.call('HSET', KEYS[2], 'changes', ARGV[4], 'keys', ARGV[5], 'dueSet', KEYS[1])
if ARGV[6] ~= '' then redis.call('HSET', KEYS[2], 'data', ARGV[6]) end
redis.call('EXPIRE', KEYS[2], ttl)
redis.call('ZADD', KEYS[1], ARGV[2], id)
return #KEYS - 2
",
    )
});

/// KEYS: due set. ARGV: entry key prefix, then `ids` and the ids, or `due`,
/// the time and the limit. Takes each entry once (atomic, one taker wins):
/// removes it, its due item (in the due set the entry names, else KEYS[1])
/// and its fields in the profile hashes, which the entry lists (not
/// declared as KEYS: no cluster mode). `allow-oom`: it only removes, so a
/// full server can still be drained.
static TAKE: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r"#!lua flags=allow-oom
local due, prefix = KEYS[1], ARGV[1]
local ids
if ARGV[2] == 'due' then
  ids = redis.call('ZRANGE', due, '-inf', ARGV[3], 'BYSCORE', 'LIMIT', 0, ARGV[4])
else
  ids = {unpack(ARGV, 3)}
end
local out = {}
for _, id in ipairs(ids) do
  local entry = redis.call('HMGET', prefix .. id, 'changes', 'keys', 'data', 'dueSet')
  redis.call('ZREM', entry[4] or due, id)
  if entry[1] then
    redis.call('DEL', prefix .. id)
    for _, key in ipairs(cjson.decode(entry[2])) do redis.call('HDEL', key, id) end
    table.insert(out, {id, entry[1], entry[3]})
  end
end
return out
",
    )
});

/// One entry to hold.
pub struct PendingAdd<'a> {
    pub id: &'a str,
    /// Epoch seconds.
    pub due: f64,
    /// The due set (without prefix), e.g. `DUE` or one per tenant.
    pub due_set: &'a str,
    pub ttl: NonZeroU64,
    /// Per profile: its hash key (without prefix) and its change (JSON).
    pub parts: &'a [(String, String)],
    /// All changes of the entry (JSON list), put out again by take.
    pub changes: &'a str,
    pub data: Option<&'a str>,
}

/// Which entries to take.
pub enum Which<'a> {
    /// Each entry leaves the due set it was added to.
    Ids(&'a [String]),
    /// Entries of due set `set` (without prefix) due by `at` (epoch
    /// seconds), earliest first.
    DueBy { set: &'a str, at: f64, limit: u32 },
}

/// A taken entry: id, changes (JSON list), data (JSON).
pub type Taken = (String, String, Option<String>);

impl RedisStore {
    /// Holds the entry: its change in each profile hash, the entry and its
    /// due item, in one script.
    pub async fn pending_add(
        &self,
        add: &PendingAdd<'_>,
        deadline: Instant,
    ) -> Result<(), StateError> {
        let keys: Vec<String> = add.parts.iter().map(|(k, _)| self.raw(k)).collect();
        let listed =
            serde_json::to_string(&keys).map_err(|e| StateError::Invalid(e.to_string()))?;
        let mut invocation = ADD.key(self.raw(add.due_set));
        invocation.key(self.raw(&format!("{ENTRY}{}", add.id)));
        invocation
            .arg(add.id)
            .arg(add.due)
            .arg(add.ttl.get())
            .arg(add.changes)
            .arg(listed)
            .arg(add.data.unwrap_or(""));
        for (key, (_, change)) in keys.iter().zip(add.parts) {
            invocation.key(key).arg(change);
        }
        let mut connection = self.connection.clone();
        within::<i64>(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(())
    }

    /// Takes entries by id or by due time; ids not held are left out.
    pub async fn pending_take(
        &self,
        which: &Which<'_>,
        deadline: Instant,
    ) -> Result<Vec<Taken>, StateError> {
        let set = match which {
            Which::Ids(_) => DUE,
            Which::DueBy { set, .. } => set,
        };
        let mut invocation = TAKE.key(self.raw(set));
        invocation.arg(self.raw(ENTRY));
        match which {
            Which::Ids(ids) => {
                invocation.arg("ids").arg(*ids);
            }
            Which::DueBy { at, limit, .. } => {
                invocation.arg("due").arg(*at).arg(*limit);
            }
        }
        let mut connection = self.connection.clone();
        within(deadline, invocation.invoke_async(&mut connection)).await
    }

    /// The fields (pending id → change) of each profile hash, in one round
    /// trip (pipelined `HGETALL`).
    pub async fn pending_read(
        &self,
        keys: &[String],
        deadline: Instant,
    ) -> Result<Vec<HashMap<String, String>>, StateError> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut pipe = redis::pipe();
        for key in keys {
            pipe.cmd("HGETALL").arg(self.raw(key));
        }
        let mut connection = self.connection.clone();
        within(deadline, pipe.query_async(&mut connection)).await
    }
}
