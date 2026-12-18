//! `BatchGetItem`: dedup, chunks of 100, bounded parallel chunks, and
//! `UnprocessedKeys` retried with backoff and jitter within the deadline.
//! Keys still unprocessed at the deadline are `Unresolved`, never missing.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::types::{KeysAndAttributes, ReturnConsumedCapacity};
use futures_util::{StreamExt, stream};
use serde_json::Value;

use decyra_sdk::{Corrupt, KeyResult, StateError};

use crate::codec::{Item, Layout};
use crate::observe::{Call, units};
use crate::store::sdk;

type BatchOut = aws_sdk_dynamodb::operation::batch_get_item::BatchGetItemOutput;

const CHUNK: usize = 100;
const PARALLEL_CHUNKS: usize = 4;

/// A key's result; an item that does not decode is `Err` for that key.
type Checked = Result<KeyResult, Corrupt>;

/// Every key's result; an item that does not decode fails the read.
pub(crate) async fn batch_get(
    client: &Client,
    layout: &Layout,
    keys: &[Value],
    deadline: Instant,
) -> Result<Vec<KeyResult>, StateError> {
    decyra_sdk::strict(batch_get_checked(client, layout, keys, deadline).await?)
}

pub(crate) async fn batch_get_checked(
    client: &Client,
    layout: &Layout,
    keys: &[Value],
    deadline: Instant,
) -> Result<Vec<Checked>, StateError> {
    // Keys may live in different tables (`{field}` in the table name).
    let mut unique: HashMap<String, (String, Item)> = HashMap::new();
    let mut order = Vec::with_capacity(keys.len());
    for key in keys {
        let table = layout.table(key)?;
        let item = layout.key(key)?;
        let id = identity(&table, layout, &item);
        order.push(id.clone());
        unique.entry(id).or_insert((table, item));
    }
    let mut by_table: HashMap<String, Vec<Item>> = HashMap::new();
    for (table, item) in unique.into_values() {
        by_table.entry(table).or_default().push(item);
    }
    // Futures are built eagerly; a mapping closure inside the stream trips
    // higher-ranked lifetime inference under async_trait.
    let fetches: Vec<_> = by_table
        .iter()
        .flat_map(|(table, items)| {
            items
                .chunks(CHUNK)
                .map(|chunk| fetch_chunk(client, layout, table, chunk.to_vec(), deadline))
        })
        .collect();
    let chunks: Vec<HashMap<String, Checked>> = stream::iter(fetches)
        .buffer_unordered(PARALLEL_CHUNKS)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<_, _>>()?;
    let results: HashMap<String, Checked> = chunks.into_iter().flatten().collect();
    Ok(order
        .iter()
        .map(|id| results.get(id).cloned().unwrap_or(Ok(KeyResult::Missing)))
        .collect())
}

fn identity(table: &str, layout: &Layout, item: &Item) -> String {
    format!("{table}\u{1e}{}", layout.identity(item))
}

async fn fetch_chunk(
    client: &Client,
    layout: &Layout,
    table: &str,
    mut pending: Vec<Item>,
    deadline: Instant,
) -> Result<HashMap<String, Checked>, StateError> {
    let mut results = HashMap::new();
    for attempt in 0u32.. {
        pending = fetch_once(client, layout, table, pending, deadline, &mut results).await?;
        if pending.is_empty() {
            break;
        }
        let pause = backoff(attempt);
        // Tokio's clock, the one `sleep` and the call's deadline wait on, so
        // a paused test clock decides the loop as it decides the waits.
        if tokio::time::Instant::now() + pause >= deadline.into() {
            for item in &pending {
                let reason = "unprocessed by DynamoDB before the deadline".to_owned();
                results.insert(
                    identity(table, layout, item),
                    Ok(KeyResult::Unresolved(reason)),
                );
            }
            break;
        }
        tokio::time::sleep(pause).await;
    }
    Ok(results)
}

/// One `BatchGetItem` call; records found items and returns unprocessed keys.
async fn fetch_once(
    client: &Client,
    layout: &Layout,
    table: &str,
    keys: Vec<Item>,
    deadline: Instant,
    results: &mut HashMap<String, Checked>,
) -> Result<Vec<Item>, StateError> {
    let request = KeysAndAttributes::builder()
        .set_keys(Some(keys))
        .build()
        .map_err(|e| StateError::Invalid(e.to_string()))?;
    let call = (client.batch_get_item().request_items(table, request))
        .return_consumed_capacity(ReturnConsumedCapacity::Total)
        .send();
    let observed = Call {
        datasource: &layout.datasource,
        operation: "BatchGetItem",
        table,
    };
    let read = |o: &BatchOut| o.consumed_capacity().iter().map(|c| units(Some(c))).sum();
    let output = observed.run(deadline, call, read).await?;
    let output = output.map_err(|e| sdk(&e))?;
    let found = output.responses.and_then(|mut r| r.remove(table));
    for item in found.unwrap_or_default() {
        let id = identity(table, layout, &item);
        let result = (layout.decode_checked(item)?)
            .map(|found| found.map_or(KeyResult::Missing, KeyResult::Found));
        results.insert(id, result);
    }
    Ok(output
        .unprocessed_keys
        .and_then(|mut u| u.remove(table))
        .map_or_else(Vec::new, |k| k.keys))
}

/// Exponential backoff (10 ms base, 500 ms cap) with full jitter.
fn backoff(attempt: u32) -> Duration {
    let cap = 10u64.saturating_mul(1 << attempt.min(6)).min(500);
    let entropy = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::from(d.subsec_nanos()));
    Duration::from_millis(entropy % (cap + 1))
}
