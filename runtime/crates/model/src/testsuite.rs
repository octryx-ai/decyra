//! `TestSuite`: saved cases for a pipeline, conventionally in `tests/`.
//! Each case is a request, optional `given` values that replace steps, and
//! what must come out — the response and step values, compared as subsets
//! (an expected object names only the fields that matter). Cases run as
//! simulations: nothing is written or sent, and nothing is read from a real
//! store unless the suite names it in `liveStores`. A case that names an
//! `entrypoint` runs it as an HTTP request would: body, input contract,
//! tenant, pipeline and fallback answer; it expects that answer.

use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestSuiteSpec {
    /// The pipeline the cases run; a case with `entrypoint` needs none.
    #[serde(default)]
    pub pipeline: Option<String>,
    /// Datasources whose reads go to the real store in these cases; every
    /// other datasource starts empty (a case sees only what it writes).
    #[serde(default, rename = "liveStores")]
    pub live_stores: Vec<String>,
    pub cases: Vec<TestCase>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestCase {
    pub name: String,
    /// Run this entrypoint instead of the suite's pipeline: the answer is
    /// what an HTTP caller would get, fallback answers included.
    pub entrypoint: Option<String>,
    /// The body of an entrypoint case: text is sent as it stands (also
    /// broken JSON), anything else as JSON; without it the request's
    /// `payload`.
    pub body: Option<Value>,
    /// Step (or node) name → its value: the step does not run (in an
    /// entrypoint case: of the entrypoint's `pipelineRef`).
    #[serde(default)]
    pub given: Map<String, Value>,
    /// What arrives; instead of `payload` and `meta`.
    pub request: Option<Request>,
    #[serde(default)]
    pub payload: Value,
    /// E.g. `entrypoint` (whose input contract applies) or `params`.
    #[serde(default)]
    pub meta: Map<String, Value>,
    pub expect: Expect,
}

#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(default)]
    pub payload: Value,
    /// E.g. `entrypoint` (whose input contract applies) or `params`.
    #[serde(default)]
    pub meta: Map<String, Value>,
}

impl TestCase {
    /// The request: `request`, or `payload` and `meta` of the older form.
    pub fn request(&self) -> Request {
        self.request.clone().unwrap_or_else(|| Request {
            payload: self.payload.clone(),
            meta: self.meta.clone(),
        })
    }
}

#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// `{status, body}`; `body` is compared as a subset.
    pub response: Option<Value>,
    /// Step name → expected value (a subset).
    #[serde(default)]
    pub values: Map<String, Value>,
    /// Node id → expected output (a subset); the older name of `values`.
    #[serde(default)]
    pub nodes: Map<String, Value>,
}

/// Where `actual` differs from `expected` (objects: only the expected keys,
/// recursively; everything else equal), as a dot path; `None` when it fits.
pub fn mismatch(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Object(want), Value::Object(got)) => want.iter().find_map(|(key, value)| {
            let at = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            mismatch(value, got.get(key).unwrap_or(&Value::Null), &at)
        }),
        (want, got) if want == got => None,
        (want, got) => Some(format!("{path}: expected {want}, got {got}")),
    }
}
