//! Replacing gauge families (`replaceGauges`): a scope, a pipeline run or
//! a block node, notes every series written to its families inside it, also
//! from the blocks it runs and their `each` loops. When the scope succeeds,
//! the host keeps exactly those series of each family and drops the rest;
//! a failed scope replaces nothing.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use crate::NodeObserver;

/// The labels of one series, in declared order.
pub type Series = Vec<(String, String)>;

tokio::task_local! {
    static CURRENT: Arc<Written>;
}

/// The series written to the families of one scope.
pub(crate) struct Written {
    families: Vec<String>,
    series: Mutex<HashMap<String, HashSet<Series>>>,
    /// The enclosing scope, which sees the same writes.
    parent: Option<Arc<Written>>,
}

impl Written {
    /// A scope for `families` inside the current one, if any.
    pub fn open(families: &[String]) -> Arc<Self> {
        Arc::new(Self {
            families: families.to_vec(),
            series: Mutex::default(),
            parent: CURRENT.try_with(Arc::clone).ok(),
        })
    }

    /// Runs `work` inside this scope.
    pub async fn within<F: Future>(self: &Arc<Self>, work: F) -> F::Output {
        CURRENT.scope(Arc::clone(self), work).await
    }

    /// Hands each family's series to the host, which drops all others.
    pub fn commit(&self, observer: Option<&Arc<dyn NodeObserver>>) {
        let Some(observer) = observer else {
            return;
        };
        let series = self.series.lock().unwrap_or_else(PoisonError::into_inner);
        let none = HashSet::new();
        for family in &self.families {
            observer.replace(family, series.get(family).unwrap_or(&none));
        }
    }

    fn note(&self, family: &str, labels: &[(String, String)]) {
        if self.families.iter().any(|f| f == family) {
            let mut series = self.series.lock().unwrap_or_else(PoisonError::into_inner);
            let set = series.entry(family.to_owned()).or_default();
            set.insert(labels.to_vec());
        }
        if let Some(parent) = &self.parent {
            parent.note(family, labels);
        }
    }
}

/// Runs `work` inside `scope`, when there is one.
pub(crate) async fn within<F: Future>(scope: Option<Arc<Written>>, work: F) -> F::Output {
    match scope {
        Some(scope) => scope.within(work).await,
        None => work.await,
    }
}

/// Notes a gauge series written in the current scope, if there is one.
pub(crate) fn note(family: &str, labels: &[(String, String)]) {
    let _ = CURRENT.try_with(|scope| scope.note(family, labels));
}
