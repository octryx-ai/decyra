//! The keys of `steps:` — a pipeline or a resource as a list of operations
//! on the stream (`crate::steps`).

use super::{Section, key};

pub(crate) const TITLE: &str = "What a step can be (`steps:`)";

pub(crate) const INTRO: &str = "A pipeline or a resource written as `steps:` is a list of operations on *the* stream: \
    no step names, no `from`. Each step reads the stream as the steps before it left it. A step has one main key \
    (below) and may carry modifiers (`into`, `blank`, `local`, `onError`). The settings of a block step (`sql`, \
    `profile_read`, `publish`, …) are in [blocks.md](blocks.md); formula sets in [formula-sets.md](formula-sets.md).";

/// The order of the page.
pub(crate) const ALL: [&Section; 9] = [
    &KINDS, &MAP, &MODIFIERS, &RESOURCE, &CALC_SET, &IF, &SWITCH, &PARALLEL, &LOCK,
];

pub(crate) const KINDS: Section = Section {
    path: "steps › a step",
    about: "The main key of a step says what it does.",
    example: "steps:\n  - resource: enrich\n  - set: {channel: web}\n  - sql: {connection: db, query: 'SELECT …', result: first, into: stream}\n  - calc: score",
    keys: &[
        key("resource", "label or map", "—", "A resource of the library on the stream; its result is the stream.")
            .eg("resource: enrich"),
        key("calc", "label or map", "—", "As `resource`, for a calculation unit.").eg("calc: order_score"),
        key("calc_set", "map", "—", "The formula set of a calculation unit on the stream, with its `io`.")
            .eg("calc_set: {set: score_cuc, io: {include: io.yaml}}"),
        key("formula", "name or list", "—", "A formula set of the library (name) or written here (entries); its record is merged into the stream.")
            .eg("formula: [{total: stream.amount * 2}]"),
        key("record", "formula", "—", "A formula that gives a record (e.g. a block call); its fields are merged.")
            .eg("record: BLOCK(\"regions\", RECORD(\"COUNTRY\", stream.country))"),
        key("merge", "step or list", "—", "Values of named steps merged into the stream.").eg("merge: [lookup]"),
        key("if", "condition", "—", "A condition with `then` (and `elif`, `else`): the branch that holds.")
            .eg("if: stream.amount > 100"),
        key("switch", "formula", "—", "A value with `cases`: the steps of the case whose text equals it.")
            .eg("switch: stream.channel"),
        key("parallel", "list of lanes", "—", "Lanes at the same time, each from the current stream; their changes merged in lane order.")
            .eg("parallel: [[publish: {…}], [sqs: {…}]]"),
        key("lock", "map", "—", "Steps for one key at a time (a lease before, a release after).")
            .eg("lock: {datasourceRef: state, key: '${stream.card}', ttlSeconds: 5, steps: […]}"),
        key("<map operation>", "see below", "—", "`set`, `default`, `copy`, `rename`, `renameAll`, `keep`, `drop`, `dropEmpty`: one map on the stream.")
            .eg("set: {source: app}"),
        key("<block>", "map", "—", "Any block (`sql`, `profile_read`, `data`, `metric`, …) as written; `stream` in its settings is the stream here. Its value changes the stream only with `into`.")
            .eg("profile_read: {…}"),
    ],
};

pub(crate) const MAP: Section = Section {
    path: "steps › map operations",
    about: "Change fields of the stream. Several in one step run in this fixed order: keep → copy → rename → \
            renameAll → set → default → drop → dropEmpty.",
    example: "- copy: {AMOUNT: AMOUNT_ORIG}\n  rename: {OLD_NAME: NEW_NAME}\n  set: {source: '${stream.channel}'}\n  drop: [tmp]",
    keys: &[
        key("set", "map field → value", "—", "Sets fields; `${…}` reads values.").eg("set: {status: '${lookup.status}'}"),
        key("default", "map field → value", "—", "Sets a field only where it is missing or blank.").eg("default: {currency: EUR}"),
        key("copy", "map source → target", "—", "Copies a field; the source stays.").eg("copy: {AMOUNT: AMOUNT_ORIG}"),
        key("rename", "map old → new", "—", "Renames fields (all sources read first, then written).")
            .eg("rename: {source: channel}"),
        key("renameAll", "map", "—", "Renames every field matching `match` to `to` (regex groups `$1`), optional `substring`, `case`.")
            .eg("renameAll: {match: 'IN_(.*)', to: '$1'}"),
        key("keep", "list", "—", "Keeps only these fields.").eg("keep: [id, amount]"),
        key("drop", "list", "—", "Removes fields (also those set before in the same step).").eg("drop: [tmp, helper]"),
        key("dropEmpty", "bool", "false", "Removes every field whose value is the empty text.")
            .eg("dropEmpty: true"),
    ],
};

pub(crate) const MODIFIERS: Section = Section {
    path: "steps › modifiers",
    about: "Written beside the main key of a step.",
    example: "- sql: {connection: db, query: 'SELECT … WHERE id = $id', params: {id: '${stream.id}'}, result: first, count: n_rows}\n  into: stream\n  blank: skip",
    keys: &[
        key("into", "`stream` or field", "—", "A block's value into the stream: `stream` merges its record, a field name sets that field.")
            .eg("into: stream"),
        key("blank", "`remove` or `skip`", "write", "`remove` (with `formula`/`record`): a blank result removes the field; `skip` (with `into: stream`): a blank field leaves the stream's field.")
            .eg("blank: skip"),
        key("local", "list", "—", "With `formula: [entries]`: these names are helpers and do not go into the stream.")
            .eg("local: [tmp]"),
        key("onError", "map", "the run fails", "`{steps: […]}`: steps when the block call fails; they read the failure as `error`.")
            .eg("onError: {steps: [set: {lookup_failed: '1'}]}"),
    ],
};

pub(crate) const RESOURCE: Section = Section {
    path: "steps › resource / calc",
    about: "A resource of the library on the stream. A resource that changes no stream (it only sends, publishes or \
            holds) passes the stream on as it is, also blank.",
    example: "- resource: enrich\n- resource: {use: enrich, as: second}\n- resource: {use: send-advice, bind: {stream: advice}}",
    keys: &[
        key("use", "label", "— (required in the map form)", "The resource's label.").eg("use: enrich"),
        key("as", "name", "—", "A second use in one stream: its steps `<as>_…`, its result `<as>_<label>`.").eg("as: second"),
        key("bind", "map name → step", "—", "A call on other steps (a side stream): the resource reads the bound steps; `stream` as value is the stream here.")
            .eg("bind: {stream: advice}"),
    ],
};

pub(crate) const CALC_SET: Section = Section {
    path: "steps › calc_set",
    about: "The formula set of a calculation unit on the stream: its inputs picked and renamed from the stream (the \
            set reads them as `in`), its outputs merged back.",
    example: "- calc_set:\n    set: nca_3d_score_cuc\n    io: {inputs: {include: inputs.yaml}, outputs: {include: outputs.yaml}}",
    keys: &[
        key(
            "set",
            "name",
            "— (required)",
            "The unit's formula set (`formula_sets:` of the library).",
        )
        .eg("set: score_cuc"),
        key(
            "io",
            "map",
            "— (required)",
            "`inputs` and `outputs`: unit name → stream name (a list keeps the names).",
        )
        .eg("io: {inputs: {AMOUNT: amount}, outputs: [SCORE]}"),
    ],
};

pub(crate) const IF: Section = Section {
    path: "steps › if",
    about: "A condition in the formula language, evaluated once on the stream before; then the steps of the branch \
            that holds, and the stream as that branch left it.",
    example: "- if: stream.amount > 100\n  then: [set: {large: '1'}]\n  elif: [{stream.amount > 10: [set: {medium: '1'}]}]\n  else: [set: {small: '1'}]",
    keys: &[
        key("if", "condition", "— (required)", "The condition.").eg("if: stream.channel = \"web\""),
        key(
            "then",
            "list of steps",
            "— (required)",
            "The steps when it holds.",
        )
        .eg("then: [set: {web: '1'}]"),
        key(
            "elif",
            "list of {condition: steps}",
            "—",
            "Further conditions in order.",
        )
        .eg("elif: [{stream.x = 2: […]}]"),
        key("else", "list of steps", "—", "The steps when none holds.")
            .eg("else: [set: {web: '0'}]"),
    ],
};

pub(crate) const SWITCH: Section = Section {
    path: "steps › switch",
    about: "A value in the formula language, evaluated once; then the steps of the case whose text equals it.",
    example: "- switch: stream.channel\n  cases:\n    \"01\": [resource: parse-app]\n    \"02\": [resource: parse-browser]\n  else: [set: {channel_known: '0'}]",
    keys: &[
        key("switch", "formula", "— (required)", "The value.").eg("switch: stream.channel"),
        key(
            "cases",
            "map text → steps",
            "— (required)",
            "The steps per value.",
        )
        .eg("cases: {\"01\": [resource: parse-app]}"),
        key(
            "else",
            "list of steps",
            "—",
            "The steps when no case matches.",
        )
        .eg("else: [set: {known: '0'}]"),
    ],
};

pub(crate) const PARALLEL: Section = Section {
    path: "steps › parallel",
    about: "Lanes that run at the same time, each from the stream at this point; the step after waits for all. One \
            lane that changes the stream gives the next stream; with more, what a lane writes with map operations or \
            `into: <field>` is laid over the lane that changes it otherwise (a resource, a formula set, `into: \
            stream`: at most one such lane). Two lanes writing the same field are a load error naming both lanes and \
            the field.",
    example: "- profile_read: {…}\n  into: stream\n- parallel:\n    - [publish: {…}]\n    - [publish: {…}]\n    - [sqs: {…}]",
    keys: &[key(
        "parallel",
        "list of lanes",
        "— (required)",
        "Each lane a list of steps or one step.",
    )
    .eg("parallel: [[set: {a: '1'}], [resource: tagger]]")],
};

pub(crate) const LOCK: Section = Section {
    path: "steps › lock",
    about: "The steps for one key at a time across all processors: a lease before, a release after (also when a step \
            inside fails).",
    example: "- lock:\n    datasourceRef: state\n    key: '${stream.card}'\n    ttlSeconds: 5\n    waitMillis: 200\n    steps: [resource: update-card]",
    keys: &[
        key(
            "datasourceRef",
            "store",
            "— (required)",
            "The store that holds the leases.",
        )
        .eg("datasourceRef: state"),
        key(
            "key",
            "template",
            "— (required)",
            "The key, as the stream is at the lock.",
        )
        .eg("key: '${stream.card}'"),
        key(
            "ttlSeconds",
            "number",
            "— (required)",
            "How long a lease holds if it is not released.",
        )
        .eg("ttlSeconds: 5"),
        key(
            "waitMillis",
            "number",
            "0 (one try)",
            "How long to wait for a lease held by another run.",
        )
        .eg("waitMillis: 200"),
        key(
            "retryMillis",
            "number",
            "50",
            "The pause between tries while waiting.",
        )
        .eg("retryMillis: 20"),
        key(
            "if",
            "condition",
            "—",
            "Only when it holds is the lease taken; the steps run in any case.",
        )
        .eg("if: stream.card != ()"),
        key(
            "onLeaseError",
            "`fail` or `skip`",
            "fail",
            "A lease that cannot be had: the run fails, or the steps run without it.",
        )
        .eg("onLeaseError: skip"),
        key(
            "steps",
            "list of steps",
            "— (required)",
            "The steps under the lock.",
        )
        .eg("steps: [resource: update-card]"),
    ],
};
