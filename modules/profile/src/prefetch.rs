//! The first read of `profile_update`: every profile an event changes in one
//! batch read (one `BatchGetItem`, one `find` per collection) instead of one
//! read per profile. A key the batch leaves unresolved, or a failed batch,
//! falls back to the single read of that profile; so does every read after
//! a write conflict.

use std::time::Instant;

use decyra_sdk::{KeyResult, Record, StateStore};
use serde_json::Value;

use crate::corrupt;

/// The first read of one profile.
#[derive(Clone)]
pub(crate) enum First {
    /// What the batch answered: the stored profile (a corrupt one as its
    /// marker record), `None` when there is none.
    Batch(Option<Record>),
    /// The profile is read on its own.
    Read,
}

/// Per key: the batch's answer, or `Read` when the profile must be read on
/// its own.
pub(crate) async fn first_reads(
    store: &dyn StateStore,
    keys: &[Value],
    deadline: Instant,
) -> Vec<First> {
    if keys.len() < 2 {
        return vec![First::Read; keys.len()];
    }
    match store.batch_get_checked(keys, deadline).await {
        Ok(results) => results
            .into_iter()
            .map(|result| match result {
                Ok(KeyResult::Found(record)) => First::Batch(Some(record)),
                Ok(KeyResult::Missing) => First::Batch(None),
                Ok(KeyResult::Unresolved(_)) => First::Read,
                Err(bad) => First::Batch(Some(corrupt::record(bad))),
            })
            .collect(),
        Err(error) => {
            tracing::debug!(%error, "batch read of the changed profiles failed; reading one by one");
            vec![First::Read; keys.len()]
        }
    }
}
