//! The keys of a stream file (`streams/*.yaml`).

use super::{Section, key};

pub(crate) const ROOT: Section = Section {
    path: "streams/<name>.yaml",
    about: "One stream per file: its input, its pipeline and its output. Several streams in one file: \
            `streams: {score-stored: {input, pipeline, output}, score-live: {…}}`, each entry with the same keys.",
    example: "stream: authorize\n\
              title: Authorise a payment\n\
              channel: Authorisation\n\
              input:\n  http: POST /authorize\n  budget_ms: 300\n\
              pipeline:\n  steps:\n    - resource: enrich\n    - calc: score\n\
              output:\n  sync_response: {body: \"${stream}\"}",
    keys: &[
        key("stream", "text", "the file name", "Name of the stream."),
        key("title", "text", "—", "Title for people."),
        key(
            "channel",
            "text",
            "—",
            "The business area the stream belongs to. Display only; not compiled, bundle and digest stay the same.",
        ),
        key(
            "input",
            "map",
            "— (required)",
            "Where the stream's events come from (`input`).",
        ),
        key("pipeline", "map", "—", "What the stream does (`pipeline`)."),
        key(
            "output",
            "map",
            "—",
            "The answer and the part after it (`output`).",
        ),
    ],
};

pub(crate) const PIPELINE: Section = Section {
    path: "stream › pipeline",
    about: "What the stream does: `steps` (operations on the stream) or `processors` (named steps), not both.",
    example: "pipeline:\n  steps:\n    - resource: enrich\n    - if: stream.amount > 1000\n      then: [set: {large: \"1\"}]",
    keys: &[
        key(
            "processors",
            "list",
            "—",
            "Named steps: resources, branches, scripts, blocks.",
        ),
        key(
            "steps",
            "list",
            "—",
            "Operations on the stream, in order (see the authoring docs, `steps:`).",
        ),
        key(
            "defaults",
            "map",
            "—",
            "Defaults of every step (`timeoutMs`, `onError`).",
        ),
        key(
            "replace_gauges",
            "list",
            "—",
            "Declared gauge families each successful run replaces: afterwards they hold exactly the series the run wrote.",
        ),
    ],
};

pub(crate) const OUTPUT: Section = Section {
    path: "stream › output",
    about: "The answer and what runs after it.",
    example: "output:\n  sync_response: {body: decision}\n  after_response:\n    - script: scripts/audit.rhai\n  \
              after_response_ms: 2000",
    keys: &[
        key(
            "sync_response",
            "map",
            "—",
            "The answer (`output › sync_response`).",
        ),
        key(
            "after_response",
            "list",
            "—",
            "Processors that run after the answer is sent.",
        ),
        key(
            "after_response_ms",
            "integer (ms)",
            "`limits.after_response_ms`",
            "Time for the part after the answer.",
        ),
    ],
};

pub(crate) const SYNC_RESPONSE: Section = Section {
    path: "stream › output › sync_response",
    about: "The answer of the request.",
    example: "sync_response: {status: 200, body: \"${stream}\"}",
    keys: &[
        key("name", "text", "—", "Name of the respond step."),
        key("status", "integer", "—", "The HTTP status."),
        key(
            "body",
            "any",
            "—",
            "One field as the whole answer, or a template.",
        ),
    ],
};
