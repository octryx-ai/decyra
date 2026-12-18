//! Results of the SDK calls as store results.

use aws_sdk_dynamodb::error::{ProvideErrorMetadata, SdkError};
use decyra_sdk::{StateError, WriteOutcome};

use crate::observe::CONFLICT;

/// A failed condition check is an outcome; every other error is a failure.
pub(super) fn outcome<T, E: ProvideErrorMetadata>(
    result: Result<T, SdkError<E>>,
) -> Result<WriteOutcome, StateError> {
    match result {
        Ok(_) => Ok(WriteOutcome::Applied),
        Err(error) if error.code() == Some(CONFLICT) => Ok(WriteOutcome::ConditionFailed),
        Err(error) => Err(sdk(&error)),
    }
}

/// Short error text: code and message only, never the raw response.
pub(crate) fn sdk<E: ProvideErrorMetadata>(error: &SdkError<E>) -> StateError {
    let text = match (error.code(), error.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_owned(),
        _ => match error {
            SdkError::TimeoutError(_) => "timeout".to_owned(),
            SdkError::DispatchFailure(_) => "connection failure".to_owned(),
            _ => "request failed".to_owned(),
        },
    };
    StateError::Backend(text)
}
