//! `lock:` on the stream: its steps run for one key at a time across all
//! processors. It lowers to a `lease` (with `releaseAtEnd`), the steps and a
//! `release`; when a step inside fails, the run releases the lease as it
//! ends, so the key is not held until `ttlSeconds` pass. A failed release
//! never fails the run (`onError: skip`; the lease runs out by its ttl). A
//! failed lease fails the run, unless `onLeaseError: skip`: then the steps
//! run without the lock.
//!
//! ```yaml
//! - lock: {datasourceRef: state, key: "acct#${stream.account}", ttlSeconds: 60, waitMillis: 5000,
//!          steps: [resource: update-account]}
//! ```

use serde_json::{Map, Value, json};

use decyra_model::steps::rewrite::rename_expression;

use super::forms::{add_if, rename_value};
use super::{Lower, Place};

/// What a `lock` passes to its lease, besides `key`.
pub(crate) const LEASE: [&str; 4] = ["datasourceRef", "ttlSeconds", "waitMillis", "retryMillis"];

impl Lower {
    pub(super) fn lock(
        &mut self,
        value: &Value,
        path: &[Place],
        when: Option<&str>,
    ) -> Result<(), String> {
        let (lock, steps) = parts(value)?;
        // The key as the stream is at the lock: the release names the same.
        let mut key = lock
            .get("key")
            .cloned()
            .ok_or("lock: `key` names what is locked")?;
        rename_value(&mut key, &self.here());
        let datasource = lock.get("datasourceRef").cloned().unwrap_or(Value::Null);
        let lease = self.name();
        let mut body: Map<String, Value> = (LEASE.iter())
            .filter_map(|k| Some(((*k).to_owned(), lock.get(*k)?.clone())))
            .collect();
        body.extend([
            ("name".into(), json!(lease)),
            ("key".into(), key.clone()),
            ("releaseAtEnd".into(), json!(true)),
        ]);
        // `if` gates the lease and its release; the steps run either way.
        let only_if = (lock.get("if").and_then(Value::as_str))
            .map(|cond| rename_expression(cond, &self.here()).0);
        if let Some(cond) = &only_if {
            body.insert("if".into(), json!(cond));
        }
        if skips_lease_error(lock)? {
            body.insert("onError".into(), json!("skip"));
        }
        self.guarded("lease", Value::Object(body), path, when);
        let mut here = path.to_vec();
        here.extend([Place::Key("lock".into()), Place::Key("steps".into())]);
        self.list(steps, &here, when)?;
        // A failed release never fails the run: the lease runs out by its ttl.
        let mut release = json!({
            "name": self.name(), "datasourceRef": datasource, "key": key,
            "owner": format!("${{{lease}.owner}}"), "onError": "skip",
        });
        if let Some(cond) = only_if {
            release["if"] = json!(cond);
        }
        self.guarded("release", release, path, when);
        Ok(())
    }

    fn guarded(&mut self, kind: &str, mut body: Value, path: &[Place], when: Option<&str>) {
        if let Some(w) = when {
            add_if(&mut body, w);
        }
        self.push(json!({ kind: body }), path);
    }
}

/// The settings of a `lock` and its steps.
fn parts(value: &Value) -> Result<(&Map<String, Value>, &Vec<Value>), String> {
    let lock = value
        .as_object()
        .ok_or("lock: {datasourceRef, key, ttlSeconds, steps}")?;
    let known =
        |k: &str| LEASE.contains(&k) || matches!(k, "key" | "steps" | "if" | "onLeaseError");
    if let Some(k) = lock.keys().find(|k| !known(k)) {
        return Err(format!("lock: no setting '{k}'"));
    }
    let steps = lock
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("lock: `steps` is a list of steps")?;
    Ok((lock, steps))
}

/// `onLeaseError: skip` (the steps run without the lock) or `fail` (default).
fn skips_lease_error(lock: &Map<String, Value>) -> Result<bool, String> {
    match lock.get("onLeaseError").and_then(Value::as_str) {
        None | Some("fail") => Ok(false),
        Some("skip") => Ok(true),
        Some(other) => Err(format!("lock: onLeaseError '{other}': `fail` or `skip`")),
    }
}
