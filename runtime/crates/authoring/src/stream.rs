//! Streams: per entrypoint `input`, `pipeline.processors` (order is
//! execution) and `output` (`sync_response`, `after_response`). A file
//! under `streams/` holds one stream (`stream: <name>`, or the file name)
//! or several (`streams: {<name>: {…}}`).

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::fields::{At, Problems, is_name, known_keys, map, number, text};
use crate::input::{self, Input};
use crate::procs::{Proc, procs};
use crate::source::{Doc, Src};

pub(crate) struct Stream {
    pub name: String,
    pub title: Option<String>,
    /// The business area the stream belongs to (display only, not compiled).
    pub channel: Option<String>,
    pub input: Input,
    pub procs: Vec<Proc>,
    /// Today's `defaults` of a pipeline (`timeoutMs`, `onError`).
    pub defaults: Option<Value>,
    pub replace_gauges: Option<Value>,
    /// The settings of the `respond` step (`status`, `body`).
    pub respond: Option<(Map<String, Value>, Src)>,
    pub after: Vec<Proc>,
    pub after_ms: Option<u64>,
    pub src: Src,
}

/// The streams of one file.
pub(crate) fn parse(doc: &Doc, p: &mut Problems) -> Vec<Stream> {
    let at = At::root(doc);
    let Some(root) = map(&doc.value, &at, p) else {
        return Vec::new();
    };
    if let Some(many) = root.get("streams") {
        known_keys(root, &["streams"], &at, p);
        let at = at.key("streams");
        let Some(many) = map(many, &at, p) else {
            return Vec::new();
        };
        return (many.iter())
            .filter_map(|(name, value)| one(name, value, &at.key(name), p))
            .collect();
    }
    let stem = doc.file.rsplit('/').next().unwrap_or_default();
    let stem = stem.split('.').next().unwrap_or_default().to_owned();
    let name = text(root, "stream", &at, p).unwrap_or(stem);
    one(&name, &doc.value, &at, p).into_iter().collect()
}

fn one(name: &str, value: &Value, at: &At, p: &mut Problems) -> Option<Stream> {
    let stream = map(value, at, p)?;
    known_keys(stream, &crate::reference::STREAM.names(), at, p);
    if !is_name(name) {
        let message =
            format!("stream '{name}': expected a name of a-z, 0-9, '-', '_' (1-63 characters)");
        p.push(at.problem(Code::Name, message));
        return None;
    }
    let Some(input) = stream.get("input") else {
        p.push(at.problem(
            Code::Authoring,
            format!("stream '{name}': expected `input`"),
        ));
        return None;
    };
    let input = input::parse(input, &at.key("input"), p)?;
    let (procs, defaults, replace_gauges) =
        pipeline(stream.get("pipeline"), &at.key("pipeline"), p);
    let (respond, after, after_ms) = output(stream.get("output"), &at.key("output"), p);
    Some(Stream {
        name: name.to_owned(),
        title: text(stream, "title", at, p),
        channel: text(stream, "channel", at, p),
        input,
        procs,
        defaults,
        replace_gauges,
        respond,
        after,
        after_ms,
        src: at.src(),
    })
}

type Pipeline = (Vec<Proc>, Option<Value>, Option<Value>);

fn pipeline(value: Option<&Value>, at: &At, p: &mut Problems) -> Pipeline {
    let Some(pipeline) = value.and_then(|v| map(v, at, p)) else {
        return (Vec::new(), None, None);
    };
    known_keys(pipeline, &crate::reference::PIPELINE.names(), at, p);
    let procs = match pipeline.get("steps") {
        Some(steps) if !pipeline.contains_key("processors") => crate::steps::of_steps(
            steps,
            ("stream", "event", Some("stream")),
            &at.key("steps"),
            p,
        ),
        _ => procs(pipeline.get("processors"), &at.key("processors"), p),
    };
    let defaults = pipeline.get("defaults").cloned();
    (procs, defaults, pipeline.get("replace_gauges").cloned())
}

type Output = (Option<(Map<String, Value>, Src)>, Vec<Proc>, Option<u64>);

fn output(value: Option<&Value>, at: &At, p: &mut Problems) -> Output {
    let Some(output) = value.and_then(|v| map(v, at, p)) else {
        return (None, Vec::new(), None);
    };
    known_keys(output, &crate::reference::OUTPUT.names(), at, p);
    let respond = output.get("sync_response").and_then(|value| {
        let at = at.key("sync_response");
        let respond = map(value, &at, p)?;
        known_keys(respond, &crate::reference::SYNC_RESPONSE.names(), &at, p);
        Some((respond.clone(), at.src()))
    });
    let after = procs(output.get("after_response"), &at.key("after_response"), p);
    (respond, after, number(output, "after_response_ms", at, p))
}
