//! Leases in one call each: an upsert that matches only a document of the
//! same owner or an expired one (another live document makes the insert
//! fail on its `_id`), and a delete that matches only the owner's live
//! lease.

use std::time::Instant;

use decyra_sdk::StateError;
use mongodb::bson::{DateTime, doc};
use serde_json::Value;

use crate::layout::live;
use crate::observe::{self, duplicate};
use crate::store::{MongoStore, backend};

impl MongoStore {
    pub(crate) async fn lease_document(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let (name, collection) = self.collection(key)?;
        let id = self.layout.id(key)?;
        let filter = doc! {"_id": &id, "$or": [{"owner": owner}, {"$nor": [live()]}]};
        let value = self.layout.encode(&decyra_sdk::lease_value(owner))?;
        let document = doc! {
            "_id": &id,
            "value": {"$literal": value},
            "owner": owner,
            "version": {"$add": [{"$ifNull": ["$version", 0_i64]}, 1_i64]},
            "expires_at": DateTime::from_millis(expires_at.saturating_mul(1000)),
        };
        let pipeline = vec![doc! {"$replaceWith": document}];
        let call = async move { collection.update_one(filter, pipeline).upsert(true).await };
        match observe::run(&self.datasource, "updateOne", &name, deadline, call).await? {
            Ok(_) => Ok(true),
            Err(error) if duplicate(&error) => Ok(false),
            Err(error) => Err(backend(&error)),
        }
    }

    pub(crate) async fn release_document(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let (name, collection) = self.collection(key)?;
        let filter = doc! {"$and": [{"_id": self.layout.id(key)?, "owner": owner}, live()]};
        let call = async move { collection.delete_one(filter).await };
        let ran = observe::run(&self.datasource, "deleteOne", &name, deadline, call);
        Ok(ran.await?.map_err(|e| backend(&e))?.deleted_count == 1)
    }
}
