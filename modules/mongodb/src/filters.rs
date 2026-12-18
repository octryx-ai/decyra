//! Filters of conditional writes and the item times of a document.

use decyra_sdk::{Condition, Stamp};
use mongodb::bson::{DateTime, Document, doc};

use crate::layout::live;

/// The filter of a conditional put, and whether it may insert.
pub(crate) fn filter(id: &str, condition: Condition) -> (Document, bool) {
    match condition {
        Condition::NotExists => (doc! {"_id": id, "$nor": [live()]}, true),
        Condition::Exists => (doc! {"$and": [{"_id": id}, live()]}, false),
        Condition::VersionIs(v) => (
            doc! {"$and": [{"_id": id, "version": i64::try_from(v).unwrap_or(i64::MAX)}, live()]},
            false,
        ),
    }
}

/// `document` with the item times of `stamp`.
pub(crate) fn stamped(mut document: Document, stamp: Stamp) -> Document {
    if let Some(at) = stamp.updated_at {
        document.insert("updated_at", at);
    }
    if let Some(at) = stamp.expires_at {
        document.insert("expires_at", DateTime::from_millis(at.saturating_mul(1000)));
    }
    document
}
