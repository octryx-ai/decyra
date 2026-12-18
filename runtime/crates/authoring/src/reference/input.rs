//! The keys of a stream's `input`.

use super::{Key, Section, key};

pub(crate) const INPUT: Section = Section {
    path: "stream › input",
    about: "Exactly one trigger (`http`, `queue`, `cron`, `feed`, `via`, `run`) and the settings of the input.",
    example: "input:\n  http: POST /authorize\n  contract: {fields: {card: {type: text, required: true}}}\n  \
              budget_ms: 300\n  fallback: {status: 200, body: {decision: review}, on_invalid_input: true}",
    keys: &INPUT_KEYS,
};

const INPUT_KEYS: [Key; 20] = [
    key(
        "http",
        "`\"METHOD /path\"`, a map, or a list",
        "—",
        "An HTTP entrypoint; a list gives one entrypoint per entry (`<stream>`, `<stream>-2`, …) with the same pipeline.",
    ),
    key(
        "queue",
        "map",
        "—",
        "A queue input (`type`, default `sqs`, with the module's settings).",
    ),
    key(
        "cron",
        "text or map",
        "—",
        "A schedule (`\"* * * * *\"` or `{schedule, lockRef, tenants, …}`).",
    ),
    key(
        "feed",
        "map `{http, by, streams, else}`",
        "—",
        "An HTTP input that runs another stream chosen by a payload field; a feed has no processors of its own.",
    ),
    key(
        "via",
        "text (stream)",
        "—",
        "No input of its own: reached only through `route` or `runs` of another stream.",
    ),
    key(
        "run",
        "`true`",
        "—",
        "No input of its own: runs only by hand (`/_decyra/run/<stream>`, test tools).",
    ),
    key(
        "contract",
        "map or text (stream)",
        "—",
        "The input contract (`fields`, `unknown`); a text: as that stream's.",
    ),
    key(
        "schema",
        "file",
        "—",
        "A JSON Schema the input must match (`inputSchema`).",
    ),
    key(
        "tenant_field",
        "text (dot path)",
        "`tenants.field`",
        "The payload field naming the tenant, for this input.",
    ),
    key(
        "budget_ms",
        "integer (ms)",
        "`limits.budget_ms`",
        "The stream's budget for this input.",
    ),
    key(
        "fallback",
        "map or text (stream)",
        "—",
        "HTTP: the answer when the pipeline fails or misses its deadline (`fallback`); a text: as that stream's.",
    ),
    key(
        "status",
        "integer",
        "—",
        "HTTP: the status of every answer, whatever the pipeline says (e.g. 202).",
    ),
    key(
        "empty_body",
        "boolean",
        "false",
        "HTTP: successful answers carry no body (e.g. 202 for an accepted event); the status stays.",
    ),
    key(
        "server_timing",
        "boolean",
        "false",
        "HTTP: answer with a `Server-Timing` header (total, each node before the response, trace id).",
    ),
    key(
        "route",
        "map `{by, streams}`",
        "—",
        "Streams chosen by a payload field (e.g. a message kind); other events run this stream.",
    ),
    key(
        "tenant_streams",
        "map tenant → stream",
        "—",
        "Streams that replace this one for one tenant.",
    ),
    key(
        "runs",
        "text (stream)",
        "—",
        "Runs the processors of another stream instead of its own.",
    ),
    key(
        "background",
        "map",
        "—",
        "HTTP and feed: an own pool for the part after the response (`background`).",
    ),
    key(
        "names",
        "map",
        "—",
        "HTTP, queue and feed: rename the event's keys when it is taken in (`names`).",
    ),
    key(
        "set",
        "map",
        "—",
        "Constants added to the event after `names`; they override.",
    ),
];

pub(crate) const NAMES: Section = Section {
    path: "stream › input › names",
    about: "Renames the event's top-level keys before the contract, the schema, the tenant field and `route` read \
            them.",
    example: "names: {prefix: IDVAR_, case: upper, keep_json: [acceptLanguage], drop: [dsURL], flatten: true, drop_null: true}",
    keys: &[
        key("prefix", "text", "\"\"", "Put before every key."),
        key(
            "case",
            "`upper`, `lower` or `as_is`",
            "as_is",
            "The case of a renamed key.",
        ),
        key(
            "keep_json",
            "list of keys",
            "[]",
            "Keys (as they arrive) whose value is always text: objects, arrays, numbers and booleans as compact JSON.",
        ),
        key(
            "drop",
            "list of keys",
            "[]",
            "Keys (as they arrive) removed from the event.",
        ),
        key(
            "flatten",
            "boolean",
            "false",
            "Nested objects become keys of their own, one per leaf (`order.itemId` → `F_ORDER_ITEMID`).",
        ),
        key(
            "separator",
            "text",
            "\"_\"",
            "What joins a parent's name and its child's key with `flatten`.",
        ),
        key(
            "drop_null",
            "boolean",
            "false",
            "Keys with JSON `null` are removed (top level and flattened leaves), so a null is a missing field.",
        ),
    ],
};

pub(crate) const BACKGROUND: Section = Section {
    path: "stream › input › background",
    about: "HTTP and feed: own places for the part after the response. Only when all `workers + queue` places are \
            taken does a request get the fallback answer (503 without one).",
    example: "background: {workers: 4, queue: 500}",
    keys: &[
        key("workers", "integer", "—", "At most so many run at once."),
        key(
            "queue",
            "integer",
            "—",
            "Up to so many more wait in memory for a worker of this input.",
        ),
    ],
};

pub(crate) const FEED: Section = Section {
    path: "stream › input › feed",
    about: "An HTTP input that hands each event to the stream its field names.",
    example: "feed: {http: \"POST /feed\", by: kind, streams: {refund: refund}, else: authorize}",
    keys: &[
        key(
            "http",
            "`\"METHOD /path\"`",
            "— (required)",
            "The route of the feed.",
        ),
        key(
            "by",
            "text (field)",
            "— (required)",
            "The payload field that chooses the stream.",
        ),
        key(
            "streams",
            "map value → stream",
            "{}",
            "The stream for each value of the field.",
        ),
        key(
            "else",
            "text (stream)",
            "— (required)",
            "The stream for every other value.",
        ),
    ],
};

pub(crate) const FALLBACK: Section = Section {
    path: "stream › input › fallback",
    about: "HTTP: the answer when the pipeline fails or misses its deadline (instead of 500/504), and when the \
            port's `max_parallel` or the input's `background` places are taken; the detail goes to log and trace.",
    example: "fallback: {status: 200, body: {decision: review}, on_invalid_input: true}",
    keys: &[
        key(
            "status",
            "integer",
            "—",
            "The status of the fallback answer.",
        ),
        key(
            "body",
            "any",
            "—",
            "The body (a template over `event` and `meta`).",
        ),
        key(
            "script",
            "file (`.rhai`)",
            "—",
            "Instead of `body`: a script that returns the whole body.",
        ),
        key(
            "on_invalid_input",
            "boolean",
            "—",
            "Also answer this way when the input is not JSON or breaks the input contract (instead of 400).",
        ),
    ],
};
