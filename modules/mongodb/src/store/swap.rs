//! `put_replacing`: the unconditional replace of `put` as one
//! `findOneAndUpdate` that hands back the document it replaced, so a writer
//! that needs the old value (held entries) makes one round trip, not two.

use std::time::Instant;

use decyra_sdk::{Corrupt, Record, Stamp, StateError};
use mongodb::bson::{Bson, DateTime, doc};
use mongodb::options::ReturnDocument;
use serde_json::Value;

use super::MongoStore;
use super::backend;
use crate::filters::stamped;
use crate::layout::{Layout, now_ms};
use crate::observe;

pub(super) async fn put_replacing(
    store: &MongoStore,
    key: &Value,
    value: &Value,
    stamp: Stamp,
    deadline: Instant,
) -> Result<Option<Record>, StateError> {
    let (name, collection) = store.collection(key)?;
    let id = store.layout.id(key)?;
    let value = doc! {"_id": &id, "value": {"$literal": store.layout.encode(value)?}};
    let mut document = stamped(value, stamp);
    document.insert(
        "version",
        doc! {"$add": [{"$ifNull": ["$version", 0_i64]}, 1_i64]},
    );
    let write = async move {
        (collection.find_one_and_update(doc! {"_id": id}, vec![doc! {"$replaceWith": document}]))
            .upsert(true)
            .return_document(ReturnDocument::Before)
            .await
    };
    let old = observe::run(
        &store.datasource,
        "findOneAndUpdate",
        &name,
        deadline,
        write,
    )
    .await?
    .map_err(|e| backend(&e))?;
    // An expired document is no value, as for a read.
    let now = DateTime::from_millis(i64::try_from(now_ms()).unwrap_or(i64::MAX));
    let live = |d: &mongodb::bson::Document| match d.get("expires_at") {
        Some(Bson::DateTime(at)) => *at > now,
        _ => true,
    };
    let old = old.filter(live);
    old.as_ref()
        .map(Layout::decode)
        .transpose()
        .map_err(Corrupt::into_error)
}
