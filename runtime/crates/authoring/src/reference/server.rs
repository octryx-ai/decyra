//! The keys of `server.yaml`.

use super::{Key, Section, key};

pub(crate) const ROOT: Section = Section {
    path: "server.yaml",
    about: "What the solution runs on: its stores, named data, lists, models and rule sets, plugins, metric \
            families, limits, how the request port speaks HTTP, the tenant field and which streams run on which \
            role. The file marks the folder as a solution in the project form.",
    example: "",
    keys: &ROOT_KEYS,
};

const ROOT_KEYS: [Key; 18] = [
    key("server", "text", "— (required)", "Name of the solution."),
    key("title", "text", "—", "Title for people."),
    key(
        "task",
        "text",
        "—",
        "One sentence: what the server is for. Display only; not compiled, bundle and digest stay the same.",
    ),
    key(
        "roles",
        "map role → list of streams",
        "—",
        "Which streams run on which role; `decyra compile <out> --role <role>` compiles only that role's streams.",
    ),
    key(
        "stores",
        "map name → datasource settings, or text",
        "—",
        "Each a `kind: Datasource` (the settings as its `spec`, e.g. `{type: memory}`). A text names the shared \
         store of that name under `stores:` of a library.",
    ),
    key(
        "lists",
        "list",
        "—",
        "Each a `kind: ListUse` (the entry as its spec, e.g. `{name: blocked_cards, source: lists}`).",
    ),
    key(
        "data",
        "map name → file",
        "—",
        "Named JSON or YAML files of the solution; a step reads one with `- data: <name>`.",
    ),
    key(
        "models",
        "map name → file pattern",
        "—",
        "Named models, for the overview and \"used by\".",
    ),
    key(
        "rules",
        "map name → `{rules: file}`",
        "—",
        "Named rule sets (JSON or YAML); a step runs one with `- rules: {set: <name>, …}`.",
    ),
    key("plugins", "map", "—", "Each a `kind: Plugin`."),
    key("metrics", "map", "—", "Metric families (`kind: Metrics`)."),
    key(
        "limits",
        "map",
        "—",
        "Time limits of every stream that does not set its own (`limits`).",
    ),
    key(
        "http",
        "map",
        "plain HTTP",
        "How the request port speaks HTTP (`http`): TLS, keep-alive, HTTP/2, a limit.",
    ),
    key(
        "tenants",
        "map",
        "—",
        "The tenant field of every HTTP input (`tenants`).",
    ),
    key(
        "shared",
        "list of folders",
        "—",
        "Shared folders, relative to this solution: their `library/` and `streams/` belong to the solution; a \
         server lists only the folders it uses.",
    ),
    key(
        "settings",
        "map name → purpose",
        "—",
        "When given, every `${setting:…}` of the solution must be listed (`missing-ref`): the inventory for the \
         deployment.",
    ),
    key(
        "secrets",
        "map name → purpose",
        "—",
        "As `settings`, for every `${secret:…}`.",
    ),
    key(
        "scaling",
        "map",
        "—",
        "How the server scales (e.g. `{replicas: 2, how: …}`). Display only; not compiled.",
    ),
];

pub(crate) const LIMITS: Section = Section {
    path: "server.yaml › limits",
    about: "Time limits for every stream that does not set its own.",
    example: "",
    keys: &[
        key(
            "budget_ms",
            "integer (ms)",
            "—",
            "The stream's budget: the pipeline's `timeoutMs`.",
        ),
        key(
            "after_response_ms",
            "integer (ms)",
            "—",
            "Time for the part after the response: the pipeline's `backgroundTimeoutMs`.",
        ),
        key(
            "step_ms",
            "integer (ms)",
            "—",
            "Time of one step: the pipeline's `defaults.timeoutMs`.",
        ),
    ],
};

pub(crate) const HTTP: Section = Section {
    path: "server.yaml › http",
    about: "How the request port speaks HTTP; becomes the bundle's `kind: Listener` and applies to the request \
            port of every process that loads the bundle, in every role. Without `http` the port speaks plain HTTP \
            with keep-alive and HTTP/2, no limit.",
    example: "",
    keys: &[
        key(
            "tls",
            "map",
            "no TLS",
            "TLS and client certificates (`http › tls`).",
        ),
        key(
            "keep_alive",
            "map",
            "on, no idle limit",
            "HTTP/1.1 keep-alive (`http › keep_alive`).",
        ),
        key("http2", "boolean", "true", "`false` allows HTTP/1.1 only."),
        key(
            "max_parallel",
            "integer ≥ 1",
            "no limit",
            "At most so many requests to entrypoints are in work at once; each further one gets its entrypoint's \
             fallback answer at once (503 without one), and nothing of its pipeline runs.",
        ),
        key(
            "port",
            "integer 1–65535",
            "`DECYRA_LISTEN`, else 8080",
            "The request port (all interfaces) when the environment sets no `DECYRA_LISTEN`; read at start, a \
             change applies at the next start. A process that pulls its bundle has none at start: the environment.",
        ),
        key(
            "admin_port",
            "integer 1–65535",
            "`DECYRA_ADMIN_LISTEN`, else the request port",
            "A port of its own for the admin endpoints when the environment sets no `DECYRA_ADMIN_LISTEN`; as `port`.",
        ),
    ],
};

pub(crate) const TLS: Section = Section {
    path: "server.yaml › http › tls",
    about: "TLS on the request port. The PEM never stands in the solution: values are `${secret:…}` or \
            `${setting:…}`, the key always a secret.",
    example: "",
    keys: &[
        key(
            "cert",
            "`${secret:…}` or `${setting:…}`",
            "—",
            "Certificate chain as PEM, leaf first.",
        ),
        key("key", "`${secret:…}`", "—", "Private key as PEM."),
        key(
            "client_ca",
            "`${secret:…}` or `${setting:…}`",
            "—",
            "CA certificates as PEM; turns on client certificates (mTLS). The pipeline sees a checked client \
             certificate as `meta.auth.client`.",
        ),
        key(
            "client_auth",
            "`required` or `optional`",
            "required",
            "`required` refuses a connection without a valid client certificate; `optional` serves it too but \
             checks a certificate shown. Needs `client_ca`.",
        ),
    ],
};

pub(crate) const KEEP_ALIVE: Section = Section {
    path: "server.yaml › http › keep_alive",
    about: "HTTP/1.1 keep-alive of the request port.",
    example: "",
    keys: &[
        key(
            "enabled",
            "boolean",
            "true",
            "`false` closes every HTTP/1.1 connection after its answer (`Connection: close`).",
        ),
        key(
            "idle_s",
            "integer ≥ 1 (s)",
            "no limit",
            "Closes an HTTP/1.1 connection that waits so long for its next request (only with `enabled: true`).",
        ),
    ],
};

pub(crate) const TENANTS: Section = Section {
    path: "server.yaml › tenants",
    about: "The tenant of a request.",
    example: "",
    keys: &[key(
        "field",
        "text (dot path)",
        "—",
        "The payload field that names the tenant (`tenantField` of every HTTP input; becomes `meta.tenant`).",
    )],
};
