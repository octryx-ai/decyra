//! Every MongoDB call as operational series (`decyra_dependency_*`): its
//! time and error code. A call that misses the deadline ends in the
//! background (`decyra_sdk::late`), so its pooled connection is kept.

use std::future::Future;
use std::time::Instant;

use decyra_sdk::{StateError, late, ops};
use mongodb::error::{Error, ErrorKind, WriteFailure};

/// Runs `call` until `deadline` and records it under `datasource` and
/// `operation` (`find`, `findMany`, `replaceOne`). A refused duplicate key
/// is an expected outcome of a condition, counted as a conflict.
pub(crate) async fn run<T: Send + 'static>(
    datasource: &str,
    operation: &'static str,
    collection: &str,
    deadline: Instant,
    call: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<Result<T, Error>, StateError> {
    let started = Instant::now();
    let Some(result) = late::finish(datasource, operation, deadline, Box::pin(call)).await else {
        ops::record_call(datasource, operation, started, Some("timeout"));
        return Err(StateError::Timeout);
    };
    let code = match &result {
        Ok(_) => None,
        Err(error) if duplicate(error) => {
            ops::count_conflict(datasource, collection);
            None
        }
        Err(error) => Some(code(error)),
    };
    ops::record_call(datasource, operation, started, code.as_deref());
    Ok(result)
}

/// A duplicate `_id`: from a write, or from `findAndModify` as a command.
pub(crate) fn duplicate(error: &Error) -> bool {
    match &*error.kind {
        ErrorKind::Write(WriteFailure::WriteError(e)) => e.code == 11000,
        ErrorKind::Command(e) => e.code == 11000,
        _ => false,
    }
}

/// The server's code name, or the kind of failure without one.
fn code(error: &Error) -> String {
    match &*error.kind {
        ErrorKind::Command(e) if !e.code_name.is_empty() => e.code_name.clone(),
        ErrorKind::Write(_) | ErrorKind::BulkWrite(_) => "write".into(),
        ErrorKind::Io(_) | ErrorKind::ConnectionPoolCleared { .. } => "io".into(),
        ErrorKind::ServerSelection { .. } => "server_selection".into(),
        ErrorKind::Authentication { .. } => "authentication".into(),
        ErrorKind::DnsResolve { .. } => "dns".into(),
        _ => "error".into(),
    }
}
