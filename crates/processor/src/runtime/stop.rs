//! The stop sequence: not ready first, the listener only after a delay.

use std::sync::atomic::Ordering;

use tracing::info;

use super::Runtime;

impl Runtime {
    /// On `signal`: not ready at once, still serving for the ready delay
    /// so load balancers and endpoints stop sending; then the listener
    /// stops (the caller drains).
    pub async fn stop_after(&self, signal: impl Future<Output = ()>) {
        signal.await;
        let delay = self.settings.shutdown_ready_delay;
        info!(
            delay_ms = delay.as_millis(),
            "stopping: not ready, still serving"
        );
        self.stopping.store(true, Ordering::Relaxed);
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = self.shutdown.cancelled() => {}
        }
        info!("shutting down");
        self.shutdown.cancel();
    }
}
