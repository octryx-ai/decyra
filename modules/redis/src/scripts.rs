//! The Lua scripts of the state store. Flagged (`#!lua`, Redis/Valkey 7+)
//! so `maxmemory` applies; those that only delete may run at the limit
//! (`allow-oom`).

/// Checks the condition, then writes value and version (the stored one
/// plus one) and the item times. `keep`: an update keeps the item's expiry
/// and update time.
pub(crate) const PUT: &str = r"#!lua
local current = redis.call('HGET', KEYS[1], 'ver')
local condition, expected = ARGV[1], tonumber(ARGV[2])
if condition == 'exists' and not current then return 0 end
if condition == 'absent' and current then return 0 end
if condition == 'version' and (not current or tonumber(current) ~= expected) then return 0 end
local at, upd = -1, ARGV[4]
if ARGV[6] == 'keep' and current then
  at = redis.call('PEXPIRETIME', KEYS[1])
  upd = redis.call('HGET', KEYS[1], 'upd') or ''
end
redis.call('DEL', KEYS[1])
redis.call('HSET', KEYS[1], 'v', ARGV[3], 'ver', (tonumber(current) or 0) + 1)
if upd ~= '' then redis.call('HSET', KEYS[1], 'upd', upd) end
if at > 0 then redis.call('PEXPIREAT', KEYS[1], at) end
if ARGV[5] ~= '' then redis.call('EXPIREAT', KEYS[1], ARGV[5]) end
return 1
";

/// Value and version, and the item deleted; nil when there is none.
pub(crate) const TAKE: &str = r"#!lua flags=allow-oom
local row = redis.call('HMGET', KEYS[1], 'v', 'ver')
if not row[1] then return false end
redis.call('DEL', KEYS[1])
return row
";

/// Free (or expired, which Redis already removed) or held by ARGV[1]: the
/// lease is written with its owner and expiry.
pub(crate) const LEASE: &str = r"#!lua
if redis.call('EXISTS', KEYS[1]) == 1 and redis.call('HGET', KEYS[1], 'own') ~= ARGV[1] then
  return 0
end
local current = tonumber(redis.call('HGET', KEYS[1], 'ver')) or 0
redis.call('HSET', KEYS[1], 'v', ARGV[2], 'ver', current + 1, 'own', ARGV[1])
redis.call('EXPIREAT', KEYS[1], ARGV[3])
return 1
";

/// Deletes the lease only for its owner.
pub(crate) const RELEASE: &str = r"#!lua flags=allow-oom
if redis.call('HGET', KEYS[1], 'own') == ARGV[1] then
  return redis.call('DEL', KEYS[1])
end
return 0
";
