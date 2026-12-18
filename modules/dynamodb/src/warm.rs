//! Keep-warm (`keepWarm`): when no request has used the client for the
//! interval, one `DescribeTable` (free, no capacity used) keeps its pooled
//! connections open, so the first request after a quiet phase does not pay
//! for a new TLS connection. The task ends with the datasource.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use aws_sdk_dynamodb::Client;

/// When the client was last used.
pub(crate) struct Warm {
    started: Instant,
    /// Milliseconds after `started`.
    last: AtomicU64,
}

impl Warm {
    /// A request uses the client now.
    pub fn touch(&self) {
        let millis = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last.store(millis, Ordering::Relaxed);
    }

    fn idle(&self) -> Duration {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.started.elapsed().saturating_sub(last)
    }
}

/// How long to wait before the client is idle for `every`; zero: it is.
pub(crate) fn wait(idle: Duration, every: Duration) -> Duration {
    every.saturating_sub(idle)
}

/// Starts keeping `client` warm with calls on `table`; stops once the
/// returned handle is dropped.
pub(crate) fn start(client: Client, table: String, every: Duration) -> Arc<Warm> {
    let warm = Arc::new(Warm {
        started: Instant::now(),
        last: AtomicU64::new(0),
    });
    tokio::spawn(run(Arc::downgrade(&warm), client, table, every));
    warm
}

async fn run(warm: Weak<Warm>, client: Client, table: String, every: Duration) {
    loop {
        let Some(idle) = warm.upgrade().map(|w| w.idle()) else {
            return;
        };
        let pause = wait(idle, every);
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
            continue;
        }
        let call = client.describe_table().table_name(&table).send();
        match tokio::time::timeout(Duration::from_secs(5), call).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                let error = crate::store::sdk(&error);
                tracing::debug!(%table, %error, "keep-warm call failed");
            }
            Err(_) => tracing::debug!(%table, "keep-warm call timed out"),
        }
        match warm.upgrade() {
            Some(warm) => warm.touch(),
            None => return,
        }
    }
}
