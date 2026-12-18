//! A batch read in one round trip, however many collections its keys span:
//! one collection is a `find` with `$in`, several are one `aggregate` that
//! joins the others with `$unionWith`, each document tagged with the index
//! of its collection. The first cursor batch holds every match, so no
//! `getMore` follows (a batch is bounded by the server's 16 MiB reply).

use std::collections::HashMap;
use std::time::Instant;

use decyra_sdk::{Corrupt, KeyResult, Record, StateError};
use futures_util::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};
use mongodb::{Collection, Database};
use serde_json::Value;

use crate::layout::{Layout, live};
use crate::observe;

/// The field a union read tags each document with (not stored).
const TAG: &str = "_decyra_collection";

/// The ids wanted per collection, in first-seen order.
struct Groups {
    names: Vec<String>,
    ids: Vec<Vec<String>>,
}

/// Per input key: its collection's index and its `_id`; and the groups.
fn group(layout: &Layout, keys: &[Value]) -> Result<(Vec<(usize, String)>, Groups), StateError> {
    let mut groups = Groups {
        names: Vec::new(),
        ids: Vec::new(),
    };
    let mut wanted = Vec::with_capacity(keys.len());
    for key in keys {
        let (name, id) = (layout.collection(key)?, layout.id(key)?);
        let at = groups
            .names
            .iter()
            .position(|n| *n == name)
            .unwrap_or_else(|| {
                groups.names.push(name);
                groups.ids.push(Vec::new());
                groups.names.len() - 1
            });
        if !groups.ids[at].contains(&id) {
            groups.ids[at].push(id.clone());
        }
        wanted.push((at, id));
    }
    Ok((wanted, groups))
}

/// The live documents of `ids`.
fn live_ids(ids: &[String]) -> Document {
    doc! {"$and": [{"_id": {"$in": ids}}, live()]}
}

fn matching(ids: &[String]) -> Document {
    doc! {"$match": live_ids(ids)}
}

/// One collection: a `find`; several: one `aggregate` over all of them.
async fn fetch(
    database: &Database,
    datasource: &str,
    groups: &Groups,
    deadline: Instant,
) -> Result<Vec<Document>, StateError> {
    let wanted = groups.ids.iter().map(Vec::len).sum::<usize>();
    let batch = u32::try_from(wanted).unwrap_or(u32::MAX).max(1);
    let first: Collection<Document> = database.collection(&groups.names[0]);
    let name = groups.names[0].clone();
    let result = if groups.names.len() == 1 {
        let filter = live_ids(&groups.ids[0]);
        let read = async move {
            let cursor = first.find(filter).batch_size(batch).await?;
            cursor.try_collect::<Vec<_>>().await
        };
        observe::run(datasource, "findMany", &name, deadline, read).await?
    } else {
        let pipeline = union(groups);
        let read = async move {
            let cursor = first.aggregate(pipeline).batch_size(batch).await?;
            cursor.try_collect::<Vec<_>>().await
        };
        observe::run(datasource, "aggregate", &name, deadline, read).await?
    };
    result.map_err(|e| StateError::Backend(e.to_string()))
}

/// The pipeline of a union read: the first collection's match, then every
/// other collection's, each tagged with its index.
fn union(groups: &Groups) -> Vec<Document> {
    let tag = |at: usize| doc! {"$set": {TAG: i64::try_from(at).unwrap_or(i64::MAX)}};
    let mut pipeline = vec![matching(&groups.ids[0]), tag(0)];
    for (at, (name, ids)) in groups.names.iter().zip(&groups.ids).enumerate().skip(1) {
        let inner = vec![matching(ids), tag(at)];
        pipeline.push(doc! {"$unionWith": {"coll": name, "pipeline": inner}});
    }
    pipeline
}

/// One result per key, in input order; an item that does not decode is
/// `Err(Corrupt)` for its key.
pub(crate) async fn read(
    database: &Database,
    layout: &Layout,
    datasource: &str,
    keys: &[Value],
    deadline: Instant,
) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let (wanted, groups) = group(layout, keys)?;
    let documents = fetch(database, datasource, &groups, deadline).await?;
    let found: HashMap<(usize, String), Result<Record, Corrupt>> = documents
        .iter()
        .map(|d| {
            let at = match d.get(TAG) {
                Some(Bson::Int64(at)) => usize::try_from(*at).unwrap_or(usize::MAX),
                _ => 0,
            };
            let id = d.get_str("_id").unwrap_or_default().to_owned();
            ((at, id), Layout::decode(d))
        })
        .collect();
    Ok(wanted
        .into_iter()
        .map(|key| match found.get(&key) {
            Some(Ok(record)) => Ok(KeyResult::Found(record.clone())),
            Some(Err(corrupt)) => Err(corrupt.clone()),
            None => Ok(KeyResult::Missing),
        })
        .collect())
}
