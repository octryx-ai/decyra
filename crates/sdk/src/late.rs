//! Calls to other systems that outlive a caller who stops waiting.
//!
//! A client future dropped in the middle of a request loses its pooled
//! connection: the next call needs a new TCP/TLS connection (and a name
//! lookup), which makes the next deadline harder to meet. [`finish`] runs
//! the call as its own task instead; the caller still stops waiting at its
//! deadline, the call ends in the background (at most [`GRACE`] later)
//! and its connection goes back to the pool. At most `limit` calls run
//! like this at once (`DECYRA_LATE_CALLS`); beyond that, or with a limit of
//! 0, a call ends with its caller as before.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

/// How long a call may go on after its caller stopped waiting.
pub const GRACE: Duration = Duration::from_secs(5);

/// Calls running as their own task at once, unless configured.
pub const DEFAULT_LIMIT: usize = 1024;

static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();

/// Sets how many calls may run as their own task at once; 0 turns it off.
/// Takes effect only before the first call.
pub fn configure(limit: usize) {
    let _ = SLOTS.set(Arc::new(Semaphore::new(limit)));
}

fn slots() -> &'static Arc<Semaphore> {
    SLOTS.get_or_init(|| Arc::new(Semaphore::new(DEFAULT_LIMIT)))
}

/// Runs `call` until `deadline`; `None` when the deadline came first. The
/// call itself may go on for [`GRACE`] after that, counted in
/// `decyra_dependency_late_total` by `datasource` and `operation`.
pub async fn finish<T: Send + 'static>(
    datasource: &str,
    operation: &str,
    deadline: Instant,
    call: impl Future<Output = T> + Send + 'static,
) -> Option<T> {
    let Ok(permit) = slots().clone().try_acquire_owned() else {
        return tokio::time::timeout_at(deadline.into(), call).await.ok();
    };
    let waiting = Arc::new(AtomicBool::new(true));
    let still = waiting.clone();
    let (datasource, operation) = (datasource.to_owned(), operation.to_owned());
    let task = tokio::spawn(async move {
        let _permit = permit;
        let result = tokio::time::timeout_at((deadline + GRACE).into(), call).await;
        if !still.load(Ordering::Acquire) {
            let outcome = if result.is_ok() {
                "finished"
            } else {
                "abandoned"
            };
            crate::ops::count_late(&datasource, &operation, outcome);
        }
        result.ok()
    });
    let mut caller = Caller {
        waiting,
        done: false,
    };
    match tokio::time::timeout_at(deadline.into(), task).await {
        Ok(Ok(value)) => {
            caller.done = true;
            value
        }
        Ok(Err(failed)) if failed.is_panic() => std::panic::resume_unwind(failed.into_panic()),
        _ => None,
    }
}

/// Marks the call as left alone when the caller stops waiting, also when
/// its future is dropped from outside (e.g. a node's own deadline).
struct Caller {
    waiting: Arc<AtomicBool>,
    done: bool,
}

impl Drop for Caller {
    fn drop(&mut self) {
        if !self.done {
            self.waiting.store(false, Ordering::Release);
        }
    }
}
