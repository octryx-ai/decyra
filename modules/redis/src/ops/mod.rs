//! Short-lived state as nodes on the datasource's server and key prefix:
//! `redis_counter`, `redis_hash`, `redis_due`, `redis_claim`,
//! `redis_seen`/`redis_mark` and `redis_get` (plain string keys). The store
//! is their `Connection.native` handle. None is simulatable: most write,
//! and a simulation drops native handles, so not even a read could compile.

mod claim;
mod counter;
mod due;
mod get;
mod hash;
mod seen;

use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::{CompileCx, Eval, Registry, Template};
use serde_json::Value;

use crate::store::RedisStore;

pub(crate) fn register(registry: &mut Registry) {
    registry.node(counter::CounterType);
    registry.node(hash::HashType);
    registry.node(due::DueType);
    registry.node(claim::ClaimType);
    registry.node(seen::SeenType);
    registry.node(seen::MarkType);
    registry.node(get::GetType);
}

/// The redis server of datasource `name`; refused when its values are
/// encrypted (these operations store them plain).
fn server(cx: &CompileCx, name: &str) -> Result<Arc<RedisStore>, String> {
    let connection = cx.connection(name)?;
    if connection.native::<decyra_sdk::Encrypted>().is_some() {
        return Err(format!(
            "Datasource '{name}' encrypts its values; redis operations would store them \
             plain: use steps that go through its state store (profiles, write, update)"
        ));
    }
    connection
        .native::<RedisStore>()
        .ok_or_else(|| format!("Datasource '{name}' is not a redis datasource"))
}

/// The prefixed key the template resolves to.
fn key(server: &RedisStore, ev: &mut Eval<'_>, template: &Template) -> Result<String, String> {
    server
        .key(&ev.template(template)?)
        .map_err(|e| e.to_string())
}

/// Awaits a call before the deadline; a full server reports `Full`.
async fn within<T>(
    deadline: Instant,
    call: impl Future<Output = redis::RedisResult<T>>,
) -> Result<T, String> {
    crate::store::within(deadline, call)
        .await
        .map_err(|e| e.to_string())
}

/// Values and members are stored as JSON text; text that is not JSON
/// (written by another system) is read as a string.
fn decode(text: String) -> Value {
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

fn number(value: &Value, setting: &str) -> Result<f64, String> {
    value
        .as_f64()
        .ok_or_else(|| format!("{setting} must be a number, got {value}"))
}

/// A setting the op needs.
fn needs<'a>(op: &str, setting: &str, value: Option<&'a Value>) -> Result<&'a Value, String> {
    value.ok_or_else(|| format!("{setting}: needed by op {op}"))
}

/// Rejects a setting given for an op that does not use it.
fn only_for(op: &str, setting: &str, given: bool) -> Result<(), String> {
    if given {
        Err(format!("{setting}: only used by op {op}"))
    } else {
        Ok(())
    }
}
