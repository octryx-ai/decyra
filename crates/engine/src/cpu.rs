//! CPU time per node (`DECYRA_NODE_CPU=true`): the thread's CPU clock read
//! around every poll of a node's future, summed. A node awaiting I/O costs
//! nothing while it waits; other tasks on the same thread are not counted,
//! because they run between polls. Off by default: two clock reads per poll
//! (a system call on Linux, a few hundred nanoseconds).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use rustix::time::{ClockId, clock_gettime};

static ON: AtomicBool = AtomicBool::new(false);

/// Turns the measurement on or off for the process.
pub fn set_node_cpu(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The CPU time of the calling thread.
fn now() -> Duration {
    let t = clock_gettime(ClockId::ThreadCPUTime);
    Duration::new(
        u64::try_from(t.tv_sec).unwrap_or(0),
        u32::try_from(t.tv_nsec).unwrap_or(0),
    )
}

/// `inner` with the CPU time its polls took.
pub(crate) struct Timed<F> {
    inner: Pin<Box<F>>,
    cpu: Duration,
}

impl<F: Future> Timed<F> {
    pub(crate) fn new(inner: F) -> Self {
        Self {
            inner: Box::pin(inner),
            cpu: Duration::ZERO,
        }
    }
}

impl<F: Future> Future for Timed<F> {
    type Output = (F::Output, Duration);

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let started = now();
        let polled = self.inner.as_mut().poll(cx);
        let spent = now().saturating_sub(started);
        self.cpu += spent;
        polled.map(|output| (output, self.cpu))
    }
}
