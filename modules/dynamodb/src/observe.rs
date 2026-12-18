//! Every `DynamoDB` call as operational series: its time and error code
//! (`decyra_dependency_*`), the capacity the answer reports (requests ask
//! for `ReturnConsumedCapacity: TOTAL`, which costs nothing extra) and
//! conditional writes refused because the item changed. A refused
//! condition is an expected outcome, counted as a conflict, not an error.
//! A call that misses the deadline ends in the background
//! (`decyra_sdk::late`), so its pooled connection is kept.

use std::future::Future;
use std::time::Instant;

use aws_sdk_dynamodb::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_dynamodb::types::ConsumedCapacity;
use decyra_sdk::StateError;
use decyra_sdk::{late, ops};

/// The code of a refused condition.
pub(crate) const CONFLICT: &str = "ConditionalCheckFailedException";

/// What a call is: the datasource, the operation and its table.
pub(crate) struct Call<'a> {
    pub datasource: &'a str,
    pub operation: &'static str,
    pub table: &'a str,
}

/// The units of `consumed`, if the answer reported any.
pub(crate) fn units(consumed: Option<&ConsumedCapacity>) -> f64 {
    consumed
        .and_then(ConsumedCapacity::capacity_units)
        .unwrap_or(0.0)
}

impl Call<'_> {
    /// `read` or `write`, by operation.
    fn kind(&self) -> &'static str {
        match self.operation {
            "GetItem" | "BatchGetItem" => "read",
            _ => "write",
        }
    }

    /// Runs `call` until `deadline` and records it; `consumed` reads the
    /// capacity units from a successful answer.
    pub async fn run<T, E>(
        &self,
        deadline: Instant,
        call: impl Future<Output = Result<T, SdkError<E>>> + Send + 'static,
        consumed: impl FnOnce(&T) -> f64,
    ) -> Result<Result<T, SdkError<E>>, StateError>
    where
        T: Send + 'static,
        E: ProvideErrorMetadata + Send + 'static,
    {
        let started = Instant::now();
        // Boxed: the SDK's futures are large, and this one holds it twice.
        let call = Box::pin(call);
        let finished = late::finish(self.datasource, self.operation, deadline, call).await;
        let Some(result) = finished else {
            ops::record_call(self.datasource, self.operation, started, Some("timeout"));
            return Err(StateError::Timeout);
        };
        let code = match &result {
            Ok(output) => {
                ops::add_capacity(self.datasource, self.table, self.kind(), consumed(output));
                None
            }
            Err(error) if error.code() == Some(CONFLICT) => {
                ops::count_conflict(self.datasource, self.table);
                None
            }
            Err(error) => Some(code(error)),
        };
        ops::record_call(self.datasource, self.operation, started, code.as_deref());
        Ok(result)
    }
}

/// The AWS error code, or the kind of failure without one.
fn code<E: ProvideErrorMetadata>(error: &SdkError<E>) -> String {
    match (error.code(), error) {
        (Some(code), _) => code.to_owned(),
        (None, SdkError::TimeoutError(_)) => "timeout".to_owned(),
        (None, SdkError::DispatchFailure(_)) => "dispatch".to_owned(),
        _ => "error".to_owned(),
    }
}
