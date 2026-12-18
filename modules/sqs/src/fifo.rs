//! SQS FIFO queues: a queue URL ending in `.fifo`. Every message carries a
//! group; a message without a deduplication id needs a queue that
//! deduplicates by content. Whether it does is asked once per queue URL
//! (`GetQueueAttributes`) before the first such message, so a wrong
//! configuration fails the publishing node instead of losing the message
//! in a send buffer. When the queue cannot be asked (e.g. no
//! `sqs:GetQueueAttributes`), SQS itself decides at the send.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use aws_sdk_sqs::error::SdkError;
use aws_sdk_sqs::types::QueueAttributeName;
use decyra_sdk::StateError;

use crate::queue::{SqsQueue, code};

/// The end of every FIFO queue's name; SQS compares it as written.
const SUFFIX: &str = ".fifo";

/// True for the URL of a FIFO queue.
pub(crate) fn is_fifo(url: &str) -> bool {
    url.ends_with(SUFFIX)
}

/// Per queue URL: deduplicates by content (`Some`), or could not be asked.
#[derive(Default)]
pub(crate) struct ContentDedup(Mutex<HashMap<String, Option<bool>>>);

impl ContentDedup {
    /// Ok when `url` may take a message without a deduplication id.
    pub async fn check(&self, queue: &SqsQueue, url: &str) -> Result<(), StateError> {
        let known = self.lock().get(url).copied();
        let enabled = if let Some(enabled) = known {
            enabled
        } else {
            let enabled = ask(queue, url).await;
            self.lock().insert(url.to_owned(), enabled);
            enabled
        };
        if enabled == Some(false) {
            return Err(StateError::Invalid(format!(
                "FIFO queue {url} (datasource '{}') does not deduplicate by content: \
                 set messageDeduplicationId on publish or enable ContentBasedDeduplication",
                queue.datasource
            )));
        }
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Option<bool>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The queue's `ContentBasedDeduplication`, if SQS answered.
async fn ask(queue: &SqsQueue, url: &str) -> Option<bool> {
    let name = QueueAttributeName::ContentBasedDeduplication;
    let call = (queue.client.get_queue_attributes())
        .queue_url(url)
        .attribute_names(name.clone())
        .send();
    let code = |e: &SdkError<_>| code(e);
    let operation = "GetQueueAttributes";
    let output = decyra_sdk::ops::timed(&queue.datasource, operation, code, call).await;
    let answer = match output {
        Ok(output) => output.attributes,
        Err(error) => {
            let code = crate::queue::code(&error);
            tracing::warn!(datasource = %queue.datasource, %code, "cannot ask the FIFO queue for content-based deduplication; SQS decides at the send");
            return None;
        }
    };
    Some(answer?.get(&name)?.eq_ignore_ascii_case("true"))
}
