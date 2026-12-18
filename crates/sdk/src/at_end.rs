//! Work a run leaves for its end: when the run is over, successful or
//! failed, each registered future runs once (e.g. a `lock`'s lease is
//! released even when a step inside it failed).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Default)]
pub struct AtEnd(Mutex<Vec<Work>>);

impl AtEnd {
    pub fn push(&self, work: impl Future<Output = ()> + Send + 'static) {
        if let Ok(mut all) = self.0.lock() {
            all.push(Box::pin(work));
        }
    }

    /// Starts the registered work on the current runtime (none without
    /// one); it runs after the caller moved on.
    pub fn run(&self) {
        let all = self.0.lock().map(|mut all| std::mem::take(&mut *all));
        let Ok(all) = all else { return };
        if all.is_empty() {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            for work in all {
                runtime.spawn(work);
            }
        }
    }
}
