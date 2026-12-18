//! The record cache on the same hashes as the store: reads with pipelined
//! `HMGET`, offers with one Lua script that keeps only newer versions.

use std::time::Instant;

use decyra_sdk::{CachedCopy, Corrupt, Record, RecordCache, StateError, async_trait};
use serde_json::Value;

use crate::store::{RedisStore, within};

/// Per copy three arguments: value, version, expiry (epoch seconds). The
/// shebang (Redis/Valkey 7+) makes the server refuse it at `maxmemory`
/// without eviction; unflagged scripts would write past the limit.
pub(crate) const OFFER: &str = r"#!lua
for i, key in ipairs(KEYS) do
  local at = (i - 1) * 3
  local version = tonumber(ARGV[at + 2])
  local current = tonumber(redis.call('HGET', key, 'ver'))
  if not current or current < version then
    redis.call('DEL', key)
    redis.call('HSET', key, 'v', ARGV[at + 1], 'ver', version)
    redis.call('EXPIREAT', key, ARGV[at + 3])
  end
end
return 0
";

#[async_trait]
impl RecordCache for RedisStore {
    async fn get_many(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Option<Record>>, StateError> {
        let rows = self.rows(keys, deadline).await?;
        rows.into_iter()
            .map(|(value, version)| {
                crate::store::record(value, version).map_err(Corrupt::into_error)
            })
            .collect()
    }

    async fn offer(&self, copies: &[CachedCopy], deadline: Instant) -> Result<(), StateError> {
        if copies.is_empty() {
            return Ok(());
        }
        let mut invocation = self.offer.prepare_invoke();
        for copy in copies {
            invocation
                .key(self.key(&copy.key)?)
                .arg(self.encode(&copy.record.value)?)
                .arg(copy.record.version)
                .arg(copy.expires_at);
        }
        let mut connection = self.connection.clone();
        within::<i64>(deadline, invocation.invoke_async(&mut connection)).await?;
        Ok(())
    }

    async fn forget(&self, keys: &[Value], deadline: Instant) -> Result<(), StateError> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut del = redis::cmd("DEL");
        for key in keys {
            del.arg(self.key(key)?);
        }
        let mut connection = self.connection.clone();
        within::<i64>(deadline, del.query_async(&mut connection)).await?;
        Ok(())
    }

    /// A cache needs a memory limit and eviction; `INFO` is also allowed on
    /// managed servers (e.g. AWS), `CONFIG` is not.
    async fn check(&self, deadline: Instant) -> Result<Vec<String>, StateError> {
        let mut connection = self.connection.clone();
        let info: String = within(
            deadline,
            redis::cmd("INFO")
                .arg("memory")
                .query_async(&mut connection),
        )
        .await?;
        Ok(problems(&info))
    }
}

/// Problems in the `INFO memory` text of a cache server.
fn problems(info: &str) -> Vec<String> {
    let field = |name: &str| {
        info.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .map(str::trim)
    };
    let mut found = Vec::new();
    if field("maxmemory").is_none_or(|v| v == "0") {
        found.push("no maxmemory: the server grows until the host runs out".to_owned());
    }
    if field("maxmemory_policy").is_none_or(|v| v == "noeviction") {
        found.push("maxmemory-policy noeviction: a full cache keeps no new copies".to_owned());
    }
    found
}
