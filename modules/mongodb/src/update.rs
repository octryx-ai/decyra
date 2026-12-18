//! `update` on a document. In `bson` encoding one `findOneAndUpdate` with
//! an aggregation pipeline: an expired document starts empty, each step is
//! its own stage on `value.<path>`, the version moves on, the times stay.
//! In `zstd` encoding the value is opaque: read, apply, write back guarded
//! by the version read, again on a concurrent write.

use std::time::Instant;

use decyra_sdk::{Condition, Path, Stamp, StateError, StateStore, Step, planned_update};
use mongodb::bson::{Bson, DateTime, Document, doc};
use mongodb::options::ReturnDocument;
use serde_json::Value;

use crate::filters::filter;
use crate::layout::Layout;
use crate::observe::{self, duplicate};
use crate::store::{MongoStore, backend};

impl MongoStore {
    pub(crate) async fn update_native(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        let (name, collection) = self.collection(key)?;
        let id = self.layout.id(key)?;
        let (filter, upsert) = match condition {
            Some(condition) => filter(&id, condition),
            None => (doc! {"_id": &id}, true),
        };
        let pipeline = pipeline(steps)?;
        let call = async move {
            (collection.find_one_and_update(filter, pipeline))
                .upsert(upsert)
                .return_document(ReturnDocument::After)
                .await
        };
        let ran = observe::run(&self.datasource, "findOneAndUpdate", &name, deadline, call);
        match ran.await? {
            Ok(Some(document)) => Ok(Some(decoded(&document)?)),
            Ok(None) => Ok(None),
            Err(error) if duplicate(&error) => Ok(None),
            Err(error) => Err(backend(&error)),
        }
    }

    pub(crate) async fn update_opaque(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        loop {
            let current = self.get(key, deadline).await?;
            let Some((value, guard)) = planned_update(current.as_ref(), steps, condition)? else {
                return Ok(None);
            };
            let applied = if let Condition::VersionIs(version) = guard {
                self.set_value(key, &value, version, deadline).await?
            } else {
                let put = self.put(key, &value, Some(guard), Stamp::default(), deadline);
                put.await? == decyra_sdk::WriteOutcome::Applied
            };
            if applied {
                return Ok(Some(value));
            }
            if Instant::now() >= deadline {
                return Err(StateError::Timeout);
            }
        }
    }

    /// Value and version of the live document at `version`; its times stay.
    async fn set_value(
        &self,
        key: &Value,
        value: &Value,
        version: u64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let (name, collection) = self.collection(key)?;
        let (filter, _) = filter(&self.layout.id(key)?, Condition::VersionIs(version));
        let next = i64::try_from(version + 1).unwrap_or(i64::MAX);
        let set = doc! {"$set": {"value": self.layout.encode(value)?, "version": next}};
        let call = async move { collection.update_one(filter, set).await };
        let ran = observe::run(&self.datasource, "updateOne", &name, deadline, call);
        Ok(ran.await?.map_err(|e| backend(&e))?.matched_count == 1)
    }
}

fn decoded(document: &Document) -> Result<Value, StateError> {
    Layout::decode(document)
        .map(|record| record.value)
        .map_err(decyra_sdk::Corrupt::into_error)
}

/// The stages of an update: reset an expired document, one stage per
/// step, then the version.
fn pipeline(steps: &[Step]) -> Result<Vec<Document>, StateError> {
    let now = DateTime::from_millis(i64::try_from(crate::layout::now_ms()).unwrap_or(i64::MAX));
    let expired = doc! {"$and": [
        {"$eq": [{"$type": "$expires_at"}, "date"]},
        {"$lte": ["$expires_at", now]},
    ]};
    let mut stages = vec![
        doc! {"$replaceWith": {"$cond": [expired, {"_id": "$_id"}, "$$ROOT"]}},
        doc! {"$set": {"value": {"$ifNull": ["$value", {}]}}},
    ];
    for step in steps {
        stages.push(stage(step)?);
    }
    stages.push(doc! {"$set": {"version": {"$add": [{"$ifNull": ["$version", 0_i64]}, 1_i64]}}});
    Ok(stages)
}

fn stage(step: &Step) -> Result<Document, StateError> {
    let field = |path: &Path| format!("value.{}", path.segments().join("."));
    let bson = |value: &Value| {
        mongodb::bson::to_bson(value).map_err(|e| StateError::Invalid(e.to_string()))
    };
    Ok(match step {
        Step::Set(path, value) => doc! {"$set": {field(path): {"$literal": bson(value)?}}},
        Step::Increment(path, by) => add(&field(path), bson(by)?, Bson::Int64(0)),
        Step::IncrementFrom(path, by, start) => add(&field(path), bson(by)?, bson(start)?),
        Step::Remove(path) => doc! {"$unset": field(path)},
    })
}

fn add(field: &str, by: Bson, start: Bson) -> Document {
    let current = format!("${field}");
    doc! {"$set": {field: {"$add": [{"$ifNull": [current, start]}, by]}}}
}
