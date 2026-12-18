//! The worker of one send buffer: collects up to 10 messages (or until
//! `linger` after the first) and sends them with `SendMessageBatch`. For a
//! FIFO queue a batch ends before a second message of a group (`buffer.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_sdk_sqs::types::SendMessageBatchRequestEntry;
use decyra_sdk::ops;
use tokio::sync::{Semaphore, mpsc};

use crate::buffer::{Outgoing, Shared};

/// Most messages in one `SendMessageBatch`.
const BATCH: usize = 10;
/// Most bytes of message bodies in one batch (the request limit is 1 MiB).
const BATCH_BYTES: usize = 256 * 1024;
/// Sends of a failed batch or entry before it is given up.
const ATTEMPTS: u32 = 3;

pub(crate) async fn run(
    mut receiver: mpsc::Receiver<Outgoing>,
    shared: Arc<Shared>,
    linger: Duration,
    senders: usize,
) {
    let slots = Arc::new(Semaphore::new(senders));
    let mut carried = None;
    loop {
        let first = match carried.take() {
            Some(message) => message,
            None => match receiver.recv().await {
                Some(message) => message,
                None => break,
            },
        };
        let (batch, rest) = collect(&mut receiver, first, linger, shared.fifo).await;
        carried = rest;
        let Ok(slot) = slots.clone().acquire_owned().await else {
            break;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _slot = slot;
            send(&shared, batch).await;
        });
    }
    // Every sender has gone and the buffer is empty: wait for the last sends.
    let _ = slots
        .acquire_many(u32::try_from(senders).unwrap_or(u32::MAX))
        .await;
}

/// A batch starting with `first`, and a message that did not fit in it.
async fn collect(
    receiver: &mut mpsc::Receiver<Outgoing>,
    first: Outgoing,
    linger: Duration,
    fifo: bool,
) -> (Vec<Outgoing>, Option<Outgoing>) {
    let until = tokio::time::Instant::now() + linger;
    let mut bytes = first.body.len();
    let mut batch = vec![first];
    while batch.len() < BATCH {
        let next = match receiver.try_recv() {
            Ok(message) => Some(message),
            Err(mpsc::error::TryRecvError::Empty) => {
                tokio::time::timeout_at(until, receiver.recv())
                    .await
                    .ok()
                    .flatten()
            }
            Err(mpsc::error::TryRecvError::Disconnected) => None,
        };
        let Some(message) = next else { break };
        let full = bytes + message.body.len() > BATCH_BYTES;
        if full || (fifo && batch.iter().any(|m| m.group == message.group)) {
            return (batch, Some(message));
        }
        bytes += message.body.len();
        batch.push(message);
    }
    (batch, None)
}

/// Sends `batch`, retrying what failed (not by the sender's fault).
async fn send(shared: &Shared, mut batch: Vec<Outgoing>) {
    let total = batch.len();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
        }
        match send_once(shared, &batch).await {
            Ok(retry) => {
                // Sent, or refused by the queue (counted there).
                shared.done(batch.len() - retry.len());
                batch = retry;
            }
            Err(error) => {
                tracing::debug!(datasource = %shared.datasource, %error, "batch send failed");
            }
        }
        if batch.is_empty() {
            return;
        }
    }
    let lost = batch.len();
    tracing::warn!(datasource = %shared.datasource, lost, total, "buffered messages given up");
    ops::count_dropped(&shared.datasource, "failed", lost as u64);
    shared.done(lost);
}

/// One `SendMessageBatch`; the messages to send again. Entries refused by
/// the sender's fault (e.g. too large) are given up at once.
async fn send_once(shared: &Shared, batch: &[Outgoing]) -> Result<Vec<Outgoing>, String> {
    let call = (shared.client.send_message_batch())
        .queue_url(&shared.url)
        .set_entries(Some(entries(batch)?))
        .send();
    let started = Instant::now();
    let output = call.await;
    let code = output.as_ref().err().map(crate::queue::code);
    let operation = "SendMessageBatch";
    ops::record_call(&shared.datasource, operation, started, code.as_deref());
    let output = output.map_err(|e| crate::queue::code(&e))?;
    let mut retry = Vec::new();
    let mut refused = 0;
    for failed in output.failed() {
        let Some(message) = failed.id().parse::<usize>().ok().and_then(|i| batch.get(i)) else {
            continue;
        };
        if failed.sender_fault() {
            refused += 1;
            let (code, reason) = (failed.code(), failed.message().unwrap_or_default());
            tracing::warn!(datasource = %shared.datasource, code, reason, "message refused by the queue");
        } else {
            retry.push(message.clone());
        }
    }
    if refused > 0 {
        ops::count_dropped(&shared.datasource, "failed", refused);
    }
    Ok(retry)
}

/// The batch's entries, numbered by position (unique within the batch).
fn entries(batch: &[Outgoing]) -> Result<Vec<SendMessageBatchRequestEntry>, String> {
    batch
        .iter()
        .enumerate()
        .map(|(i, message)| {
            SendMessageBatchRequestEntry::builder()
                .id(i.to_string())
                .message_body(&message.body)
                .set_message_group_id(message.group.clone())
                .set_message_deduplication_id(message.deduplication.clone())
                .build()
                .map_err(|e| e.to_string())
        })
        .collect()
}
