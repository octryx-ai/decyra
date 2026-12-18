//! `POST /profiles/lookup`: one stored profile of a key, for the profile
//! viewer of the authoring system. The draft (usually the active release)
//! names where profiles are kept: the first `profile_read` step (else
//! `profile_update` step) of the profile type gives datasource, schema and
//! key pattern. That step alone runs as a simulation, connected like
//! `/simulate` with the workbench's own credentials, and reads the key with
//! `view: read`. Nothing is written. Rights are the caller's job; the key
//! is never logged and never answered in clear.

use std::sync::Arc;

use anyhow::Result;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use decyra_model::Bundle;
use decyra_model::pipeline::{Node, OnError};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::coded::Coded;
use super::draft::Draft;
use super::drafts::Loaded;
use super::{Bench, authorized, problem, problems};

/// The longest key looked up (as the module allows).
const MAX_KEY: usize = 512;
/// The pipeline the lookup runs as; it exists only in the lookup's copy.
const LOOKUP: &str = "profile-lookup";
const READERS: [&str; 2] = ["profile_read", "profile_update"];

/// `{field: type}` of a profile type.
type Fields = Map<String, Value>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct LookupRequest {
    draft: Draft,
    profile: String,
    key: String,
    tenant: Option<String>,
    schema_ref: Option<String>,
}

pub(super) async fn lookup(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(request): Json<LookupRequest>,
) -> Response {
    if !authorized(&bench, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Err(refusal) = refuse(&request) {
        return problem(StatusCode::BAD_REQUEST, &refusal.into());
    }
    let loaded = match bench.drafts.get(&bench.rt, &request.draft) {
        Ok(loaded) => loaded,
        Err(error) => return problem(super::draft_status(&error), &error),
    };
    let read = read(&bench, &loaded, &request).await;
    bench.rt.collect_artifacts(None).await;
    match read {
        Ok(answer) => Json(answer).into_response(),
        Err(error) => {
            let mut found = problems(&loaded.located(error));
            hide_in_messages(&mut found, &request.key);
            let body = Json(json!({"problems": found}));
            (StatusCode::UNPROCESSABLE_ENTITY, body).into_response()
        }
    }
}

fn refuse(request: &LookupRequest) -> Result<(), Coded> {
    let length = request.key.chars().count();
    if request.profile.trim().is_empty() || length == 0 || length > MAX_KEY {
        let message = format!("name the profile type and a key of 1 to {MAX_KEY} characters");
        return Err(Coded::new(
            "workbench.profile.query",
            json!({"max": MAX_KEY}),
            message,
        ));
    }
    Ok(())
}

async fn read(bench: &Bench, loaded: &Loaded, request: &LookupRequest) -> Result<Value> {
    let rt = &bench.rt;
    let _lease = rt.prepare(loaded.dir(), true).await?;
    let bundle = rt.secrets().load(loaded.dir())?;
    let (pipeline, reader, types) = reader(&bundle, request)?;
    let lookup = lookup_bundle(&bundle, &pipeline, &reader);
    let (secrets, inputs) = (rt.secrets(), [input(request)]);
    let steps = crate::simulate::simulate_bundle(&lookup, &rt.registry, &secrets, LOOKUP, &inputs);
    let mut steps = steps.await?;
    let entry = steps.pop().unwrap_or_default()["nodes"]["read"][0].take();
    Ok(answer(entry, &types, &request.key))
}

/// The step that reads (else writes) the profile type, and the type of
/// each of its fields from the schema.
fn reader(bundle: &Bundle, request: &LookupRequest) -> Result<(String, Node, Fields)> {
    let wanted = request.schema_ref.as_deref();
    for kind in READERS {
        let nodes =
            (bundle.pipelines.iter()).flat_map(|(p, r)| r.spec.nodes.iter().map(move |n| (p, n)));
        for (pipeline, node) in nodes.filter(|(_, n)| n.kind == kind) {
            let Some(schema_ref) = node.config.get("schemaRef").and_then(Value::as_str) else {
                continue;
            };
            if wanted.is_some_and(|w| w != schema_ref) {
                continue;
            }
            if let Some(types) = field_types(bundle, schema_ref, &request.profile) {
                return Ok((pipeline.clone(), node.clone(), types));
            }
        }
    }
    let message = format!(
        "no profile_read or profile_update step of the draft keeps profile type '{}'",
        request.profile
    );
    let params = json!({"profile": request.profile, "schemaRef": wanted});
    Err(Coded::new("workbench.profile.noStore", params, message).into())
}

/// `{field: type}` of `profile` in the schema file, when it has the type.
fn field_types(bundle: &Bundle, schema_ref: &str, profile: &str) -> Option<Fields> {
    let schema = decyra_model::data_file::parse(schema_ref, bundle.files.get(schema_ref)?).ok()?;
    let fields = decyra_model::profile_schema::fields(schema.get(profile)?)?;
    let types = fields
        .iter()
        .map(|(name, spec)| (name.clone(), spec["type"].clone()));
    Some(types.collect())
}

/// The draft with only the lookup: one `profile_read` on the reader's
/// datasource, schema, key pattern and overlay, and the datasources it
/// names; nothing else is compiled or connected.
fn lookup_bundle(bundle: &Bundle, pipeline: &str, reader: &Node) -> Bundle {
    let mut config = Map::new();
    // An overlay merges held contributions in; only a reader has one.
    let names: &[&str] = if reader.kind == READERS[0] {
        &["datasourceRef", "schemaRef", "key", "overlay"]
    } else {
        &["datasourceRef", "schemaRef", "key"]
    };
    for name in names {
        if let Some(value) = reader.config.get(*name) {
            config.insert((*name).to_owned(), value.clone());
        }
    }
    config.insert("keys".into(), json!("${event.keys}"));
    config.insert("view".into(), json!("read"));
    let overlay = config.get("overlay").and_then(|o| o.get("datasourceRef"));
    let used: Vec<Value> = [config.get("datasourceRef"), overlay]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let mut lookup = bundle.clone();
    lookup
        .datasources
        .retain(|name, _| used.contains(&json!(name)));
    lookup.pipelines.retain(|name, _| name == pipeline);
    if let Some(mut only) = lookup.pipelines.pop_first().map(|(_, p)| p) {
        only.name = LOOKUP.into();
        only.spec.nodes = vec![read_node(config)];
        (only.spec.steps, only.spec.parts, only.spec.replace_gauges) = Default::default();
        lookup.pipelines.insert(LOOKUP.to_owned(), only);
    }
    lookup.entrypoints.clear();
    lookup.test_suites.clear();
    (lookup.blocks, lookup.scripts, lookup.plugins) = Default::default();
    lookup
}

fn read_node(config: Map<String, Value>) -> Node {
    Node {
        id: "read".into(),
        kind: READERS[0].into(),
        depends_on: Vec::new(),
        when: None,
        timeout_ms: None,
        part: None,
        on_error: OnError::Fail,
        authored_at: None,
        config,
    }
}

/// The event: the key to read, the tenant as `meta.tenant` and
/// `tenant` (where key patterns take it from).
fn input(request: &LookupRequest) -> Value {
    let keys = json!([{"profile": request.profile, "entity": request.key}]);
    match &request.tenant {
        Some(tenant) => {
            json!({"payload": {"keys": keys, "tenant": tenant}, "meta": {"tenant": tenant}})
        }
        None => json!({"payload": {"keys": keys}}),
    }
}

/// `{found, status, fields: {name: {type, value, state, since?}}, readAt,
/// version?, error?}` from the read's entry, the key masked wherever it
/// appears.
fn answer(mut entry: Value, types: &Fields, key: &str) -> Value {
    let status = entry["status"].as_str().unwrap_or("unresolved").to_owned();
    let kept = entry["fields"].take();
    let mut fields = Map::new();
    if let Value::Object(values) = entry["value"].take() {
        for (name, value) in values {
            let mut field = Map::from_iter([
                (
                    "type".to_owned(),
                    types.get(&name).cloned().unwrap_or_default(),
                ),
                ("value".to_owned(), value),
            ]);
            if let Some(state) = kept.get(&name).and_then(Value::as_object) {
                field.extend(state.clone());
            }
            fields.insert(name, Value::Object(field));
        }
    }
    let mut fields = Value::Object(fields);
    hide(&mut fields, key, &mask(key));
    let mut answer = json!({"found": status == "found", "status": status, "fields": fields,
                            "readAt": crate::sources::timestamp(std::time::SystemTime::now())});
    for extra in ["version", "error"] {
        if let Some(value) = entry.get(extra) {
            answer[extra] = value.clone();
        }
    }
    answer
}

/// As the authoring system shows a key: the first and last two characters
/// of a key longer than eight, the rest (at most twelve) as dots; a
/// shorter key only as dots, at least four.
pub(crate) fn mask(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    let n = chars.len();
    if n <= 8 {
        return "•".repeat(n.max(4));
    }
    let (head, tail): (String, String) =
        (chars[..2].iter().collect(), chars[n - 2..].iter().collect());
    format!("{head}{}{tail}", "•".repeat((n - 4).min(12)))
}

/// Every value and every object key equal to `key`, replaced by `shown`.
fn hide(value: &mut Value, key: &str, shown: &str) {
    match value {
        Value::String(text) if text == key => shown.clone_into(text),
        Value::Array(items) => items.iter_mut().for_each(|v| hide(v, key, shown)),
        Value::Object(map) => {
            if let Some(found) = map.remove(key) {
                map.insert(shown.to_owned(), found);
            }
            map.values_mut().for_each(|v| hide(v, key, shown));
        }
        _ => {}
    }
}

/// A store's message may quote the key it failed on.
fn hide_in_messages(problems: &mut [Value], key: &str) {
    let shown = mask(key);
    for problem in problems {
        if let Some(message) = problem["message"].as_str().filter(|m| m.contains(key)) {
            problem["message"] = json!(message.replace(key, &shown));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mask;

    #[test]
    fn keys_are_masked_as_the_authoring_system_shows_them() {
        assert_eq!(mask("a1"), "••••");
        assert_eq!(mask("12345678"), "••••••••");
        assert_eq!(mask("4111110000000000"), "41••••••••••••00");
        assert_eq!(mask(&"x".repeat(40)), format!("xx{}xx", "•".repeat(12)));
    }
}
