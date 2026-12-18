//! The connection every call goes through: each command (or pipeline) is
//! timed and its errors counted by command name (`decyra_dependency_*`).
//! A call abandoned at the deadline counts as `timeout`; `NOSCRIPT` (a
//! script loaded on first use) is no error.

use std::sync::Arc;
use std::time::Instant;

use redis::aio::{ConnectionLike, ConnectionManager};
use redis::{Arg, Cmd, Pipeline, RedisFuture, RedisResult, Value};

#[derive(Clone)]
pub(crate) struct Timed {
    inner: ConnectionManager,
    datasource: Arc<str>,
}

impl Timed {
    pub fn new(inner: ConnectionManager, datasource: &str) -> Self {
        Self {
            inner,
            datasource: Arc::from(datasource),
        }
    }
}

/// The command's name, e.g. `HMGET`.
fn name(cmd: &Cmd) -> String {
    match cmd.args_iter().next() {
        Some(Arg::Simple(bytes)) => String::from_utf8_lossy(bytes).to_uppercase(),
        _ => "unknown".to_owned(),
    }
}

/// Records the call when dropped: finished with its outcome, or abandoned.
struct Pending {
    datasource: Arc<str>,
    operation: String,
    started: Instant,
    outcome: Outcome,
}

enum Outcome {
    Abandoned,
    Ok,
    Failed(String),
}

impl Pending {
    fn finish<T>(&mut self, result: &RedisResult<T>) {
        self.outcome = match result.as_ref().err().map(|e| (e.code(), e.kind())) {
            None | Some((Some("NOSCRIPT"), _)) => Outcome::Ok,
            Some((Some(code), _)) => Outcome::Failed(code.to_owned()),
            Some((None, kind)) => Outcome::Failed(format!("{kind:?}").to_lowercase()),
        };
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let code = match &self.outcome {
            Outcome::Abandoned => Some("timeout"),
            Outcome::Ok => None,
            Outcome::Failed(code) => Some(code.as_str()),
        };
        let (datasource, operation) = (&self.datasource, &self.operation);
        decyra_sdk::ops::record_call(datasource, operation, self.started, code);
    }
}

impl Timed {
    fn pending(&self, operation: String) -> Pending {
        Pending {
            datasource: Arc::clone(&self.datasource),
            operation,
            started: Instant::now(),
            outcome: Outcome::Abandoned,
        }
    }
}

impl ConnectionLike for Timed {
    fn req_packed_command<'a>(&'a mut self, cmd: &'a Cmd) -> RedisFuture<'a, Value> {
        let mut pending = self.pending(name(cmd));
        Box::pin(async move {
            let result = self.inner.req_packed_command(cmd).await;
            pending.finish(&result);
            result
        })
    }

    fn req_packed_commands<'a>(
        &'a mut self,
        pipeline: &'a Pipeline,
        offset: usize,
        count: usize,
    ) -> RedisFuture<'a, Vec<Value>> {
        let first = pipeline.cmd_iter().next().map_or_else(String::new, name);
        let mut pending = self.pending(format!("pipeline:{first}"));
        Box::pin(async move {
            let result = self
                .inner
                .req_packed_commands(pipeline, offset, count)
                .await;
            pending.finish(&result);
            result
        })
    }

    fn get_db(&self) -> i64 {
        self.inner.get_db()
    }
}
