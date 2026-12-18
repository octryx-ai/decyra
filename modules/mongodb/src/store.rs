//! Conditions as filters: `VersionIs(v)` replaces only `{_id, version: v}`,
//! `NotExists` upserts only over an expired document (an insert over a live
//! one fails on the unique `_id`). Every filter ignores expired documents.
//! A put without a condition moves the version on in one atomic update.
//! A batch read is one round trip (`batch`); `take` reads and deletes.

use std::time::Instant;

use decyra_sdk::{
    Condition, Corrupt, KeyResult, Record, Stamp, StateError, StateStore, Step, StoreCapabilities,
    WriteOutcome, async_trait,
};
use mongodb::bson::{Document, doc};
use mongodb::{Client, Collection, Database};
use serde_json::Value;

use crate::filters::{filter, stamped};
use crate::layout::{Layout, live};
use crate::observe::{self, duplicate};
use crate::{MongoConfig, batch};

mod swap;

pub struct MongoStore {
    database: Database,
    pub(crate) layout: Layout,
    pub(crate) datasource: String,
}

impl MongoStore {
    /// Parses the URI (an Atlas `mongodb+srv://` address is resolved here);
    /// connections open on first use, or at once for `expiryIndex`.
    pub async fn connect(config: &MongoConfig) -> Result<Self, String> {
        let client = Client::with_uri_str(&config.uri)
            .await
            .map_err(|e| e.to_string())?;
        let store = Self::from_client(&client, config);
        if config.expiry_index {
            crate::indexes::expiry(&store.database, &config.collection).await?;
        }
        Ok(store)
    }

    /// A store on a client the caller built (e.g. with its own event
    /// handlers); `uri` of `config` is not used.
    #[must_use]
    pub fn from_client(client: &Client, config: &MongoConfig) -> Self {
        Self {
            database: client.database(&config.database),
            layout: Layout::new(config),
            datasource: String::new(),
        }
    }

    /// The datasource name its calls are recorded under.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        name.clone_into(&mut self.datasource);
        self
    }

    pub(crate) fn collection(
        &self,
        key: &Value,
    ) -> Result<(String, Collection<Document>), StateError> {
        let name = self.layout.collection(key)?;
        let collection = self.database.collection(&name);
        Ok((name, collection))
    }
}

pub(crate) fn backend(error: &mongodb::error::Error) -> StateError {
    StateError::Backend(error.to_string())
}

#[async_trait]
impl StateStore for MongoStore {
    fn capabilities(&self) -> StoreCapabilities {
        StoreCapabilities {
            partial_update: true,
            versioned: true,
            expiring: true,
        }
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        self.get_checked(key, deadline)
            .await?
            .map_err(Corrupt::into_error)
    }

    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        let (name, collection) = self.collection(key)?;
        let filter = doc! {"$and": [{"_id": self.layout.id(key)?}, live()]};
        let read = async move { collection.find_one(filter).await };
        let found = observe::run(&self.datasource, "find", &name, deadline, read)
            .await?
            .map_err(|e| backend(&e))?;
        Ok(found.as_ref().map(Layout::decode).transpose())
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        (self.batch_get_checked(keys, deadline).await?)
            .into_iter()
            .map(|r| r.map_err(Corrupt::into_error))
            .collect()
    }

    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        batch::read(
            &self.database,
            &self.layout,
            &self.datasource,
            keys,
            deadline,
        )
        .await
    }

    fn takes(&self) -> bool {
        true
    }

    /// `findOneAndDelete` on a live document: of two takers one gets it.
    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let (name, collection) = self.collection(key)?;
        let filter = doc! {"$and": [{"_id": self.layout.id(key)?}, live()]};
        let call = async move { collection.find_one_and_delete(filter).await };
        let found = observe::run(&self.datasource, "findOneAndDelete", &name, deadline, call)
            .await?
            .map_err(|e| backend(&e))?;
        let record = found.as_ref().map(Layout::decode).transpose();
        record.map_err(Corrupt::into_error)
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let (name, collection) = self.collection(key)?;
        let id = self.layout.id(key)?;
        // Without a version in the condition the stored one moves on.
        let condition = match condition {
            Some(c @ (Condition::NotExists | Condition::VersionIs(_))) => c,
            other => {
                let value = doc! {"_id": &id, "value": {"$literal": self.layout.encode(value)?}};
                let target = (name, collection);
                let document = stamped(value, stamp);
                return replace(&self.datasource, target, document, other, deadline).await;
            }
        };
        let version = match condition {
            Condition::VersionIs(v) => v + 1,
            _ => 1,
        };
        let document = doc! {
            "_id": &id,
            "value": self.layout.encode(value)?,
            "version": i64::try_from(version).unwrap_or(i64::MAX),
        };
        let document = stamped(document, stamp);
        let (filter, upsert) = filter(&id, condition);
        let write = async move {
            collection
                .replace_one(filter, document)
                .upsert(upsert)
                .await
        };
        match observe::run(&self.datasource, "replaceOne", &name, deadline, write).await? {
            Ok(result) if result.matched_count > 0 || result.upserted_id.is_some() => {
                Ok(WriteOutcome::Applied)
            }
            Ok(_) => Ok(WriteOutcome::ConditionFailed),
            Err(error) if duplicate(&error) => Ok(WriteOutcome::ConditionFailed),
            Err(error) => Err(backend(&error)),
        }
    }

    async fn put_replacing(
        &self,
        key: &Value,
        value: &Value,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        swap::put_replacing(self, key, value, stamp, deadline).await
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        Ok(
            match self
                .update_returning(key, steps, condition, deadline)
                .await?
            {
                Some(_) => WriteOutcome::Applied,
                None => WriteOutcome::ConditionFailed,
            },
        )
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        if self.layout.is_bson() {
            self.update_native(key, steps, condition, deadline).await
        } else {
            self.update_opaque(key, steps, condition, deadline).await
        }
    }

    fn leases(&self) -> bool {
        true
    }

    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.lease_document(key, owner, expires_at, deadline).await
    }

    async fn release(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.release_document(key, owner, deadline).await
    }
}

/// A put without a version in its condition: the document replaced in one
/// atomic update that moves the stored version on by one, so a merge
/// writer that read the old version fails its condition instead of
/// overwriting the replacement. `Exists` replaces only a live document.
async fn replace(
    datasource: &str,
    (name, collection): (String, Collection<Document>),
    mut document: Document,
    condition: Option<Condition>,
    deadline: Instant,
) -> Result<WriteOutcome, StateError> {
    let id = document
        .get("_id")
        .cloned()
        .unwrap_or(mongodb::bson::Bson::Null);
    document.insert(
        "version",
        doc! {"$add": [{"$ifNull": ["$version", 0_i64]}, 1_i64]},
    );
    let pipeline = vec![doc! {"$replaceWith": document}];
    let existing = condition == Some(Condition::Exists);
    let filter = if existing {
        doc! {"$and": [{"_id": id}, live()]}
    } else {
        doc! {"_id": id}
    };
    let write = async move {
        collection
            .update_one(filter, pipeline)
            .upsert(!existing)
            .await
    };
    match observe::run(datasource, "updateOne", &name, deadline, write).await? {
        Ok(result) if existing && result.matched_count == 0 => Ok(WriteOutcome::ConditionFailed),
        Ok(_) => Ok(WriteOutcome::Applied),
        Err(error) => Err(backend(&error)),
    }
}
