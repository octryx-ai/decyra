//! `depthEverySeconds`: asks SQS for `ApproximateNumberOfMessages` of the
//! queue at that interval and shows it as `decyra_queue_depth`, until the
//! revision that holds the datasource is gone. Each ask is a call like any
//! other (`GetQueueAttributes` in `decyra_dependency_*`); a failed one
//! keeps the last value.

use std::sync::{Arc, Weak};
use std::time::Duration;

use aws_sdk_sqs::error::SdkError;
use aws_sdk_sqs::types::QueueAttributeName;

use crate::queue::{SqsQueue, code};

/// Starts asking every `seconds` (at least one).
pub(crate) fn watch(queue: &Arc<SqsQueue>, seconds: u64) -> Result<(), String> {
    if queue.is_template() {
        return Err("depthEverySeconds needs a queue URL without placeholders".into());
    }
    let every = Duration::from_secs(seconds.max(1));
    tokio::spawn(keep_asking(Arc::downgrade(queue), every));
    Ok(())
}

async fn keep_asking(queue: Weak<SqsQueue>, every: Duration) {
    loop {
        let Some(queue) = queue.upgrade() else {
            return;
        };
        if let Some(depth) = ask(&queue).await {
            decyra_sdk::ops::set_queue_depth(&queue.datasource, depth);
        }
        drop(queue);
        tokio::time::sleep(every).await;
    }
}

/// The number of waiting messages, if SQS answered.
async fn ask(queue: &SqsQueue) -> Option<i64> {
    let name = QueueAttributeName::ApproximateNumberOfMessages;
    let call = (queue.client.get_queue_attributes())
        .queue_url(&queue.queue_url)
        .attribute_names(name.clone())
        .send();
    let code = |e: &SdkError<_>| code(e);
    let operation = "GetQueueAttributes";
    let output = decyra_sdk::ops::timed(&queue.datasource, operation, code, call).await;
    output.ok()?.attributes?.get(&name)?.parse().ok()
}
