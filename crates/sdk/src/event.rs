//! What triggers hand to pipelines and get back.

use serde_json::{Map, Value};

/// Input of one execution, normalised by the trigger.
#[derive(Debug, Clone, Default)]
pub struct Event {
    pub payload: Value,
    pub meta: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
}

/// How the part after `respond` is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Answer first, continue in the bounded background pool (HTTP).
    Detach,
    /// Finish everything before returning (queues: ack after completion).
    Await,
}

/// Result of running a pipeline for a trigger.
#[derive(Debug)]
pub enum RunResult {
    /// The pipeline ran; the response is set when it has a `respond` node.
    Completed(Option<Response>),
    /// No background capacity; nothing ran.
    Busy,
    /// Deadline exceeded.
    Timeout,
    /// A node failed; carries the node id.
    Failed { node: String },
}
