//! The JSON Schema of a bundle document, generated from the model types
//! (`schemars`) and the contracts of the registered blocks: one `spec` per
//! `kind`, and per block the step form with its inputs and parameters.
//! For `yaml-language-server` and the forms of the authoring module.

use schemars::generate::{SchemaGenerator, SchemaSettings};
use serde_json::{Map, Value, json};

use crate::API_VERSION;
use crate::contract::Contract;

/// Draft-07 (what editors support best); `blocks` are the contracts of
/// every block a step may call.
pub fn bundle_schema(blocks: &[Contract]) -> Value {
    let mut generator = SchemaSettings::draft07().for_deserialize().into_generator();
    let specs = specs(&mut generator);
    let mut definitions = generator.take_definitions(true);
    definitions.insert("Step".into(), step_schema(blocks));
    let kinds: Vec<&str> = specs.iter().map(|(kind, _)| *kind).collect();
    let by_kind: Vec<Value> = (specs.iter())
        .map(|(kind, spec)| {
            json!({
                "if": {"properties": {"kind": {"const": kind}}},
                "then": {"properties": {"spec": spec}}
            })
        })
        .collect();
    envelope(&kinds, &by_kind, &definitions)
}

/// The `spec` schema of each kind.
fn specs(g: &mut SchemaGenerator) -> [(&'static str, schemars::Schema); 10] {
    use crate::{
        block, datasource, entrypoint, listener, listuse, metrics, pipeline, plugin, script,
        testsuite,
    };
    [
        ("Block", g.subschema_for::<block::BlockSpec>()),
        (
            "Datasource",
            g.subschema_for::<datasource::DatasourceSpec>(),
        ),
        (
            "Entrypoint",
            g.subschema_for::<entrypoint::EntrypointSpec>(),
        ),
        ("Listener", g.subschema_for::<listener::ListenerSpec>()),
        ("ListUse", g.subschema_for::<listuse::ListUseSpec>()),
        ("Metrics", g.subschema_for::<metrics::MetricsSpec>()),
        ("Pipeline", g.subschema_for::<pipeline::PipelineSpec>()),
        ("Plugin", g.subschema_for::<plugin::PluginSpec>()),
        ("Script", g.subschema_for::<script::ScriptSpec>()),
        ("TestSuite", g.subschema_for::<testsuite::TestSuiteSpec>()),
    ]
}

/// The document envelope: `apiVersion`, `kind`, `metadata`, `spec` by kind.
fn envelope(kinds: &[&str], by_kind: &[Value], definitions: &Map<String, Value>) -> Value {
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "Decyra bundle document",
        "type": "object",
        "required": ["apiVersion", "kind", "metadata", "spec"],
        "additionalProperties": false,
        "properties": {
            "apiVersion": {"const": API_VERSION},
            "kind": {"enum": kinds},
            "metadata": {
                "type": "object",
                "required": ["name"],
                "additionalProperties": false,
                "properties": {"name": {"type": "string", "pattern": "^[a-z0-9][a-z0-9_-]{0,62}$"}}
            },
            "spec": {"type": "object"}
        },
        "allOf": by_kind,
        "definitions": definitions,
    })
}

/// One alternative per block, plus `name@version` for blocks of a bundle.
fn step_schema(blocks: &[Contract]) -> Value {
    let mut alternatives: Vec<Value> = blocks.iter().map(block_step).collect();
    alternatives.push(json!({
        "type": "object",
        "description": "A block of the bundle: `name@version`",
        "patternProperties": {"^[a-z0-9][a-z0-9_-]*@[0-9][0-9.]*$": {"type": ["object", "null"]}},
        "additionalProperties": false,
        "minProperties": 1,
        "maxProperties": 1
    }));
    json!({"description": "One block call: `- <block>: {…}`", "anyOf": alternatives})
}

fn block_step(contract: &Contract) -> Value {
    let (properties, required) = arguments(contract);
    let body = json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": contract.other_params,
    });
    let body = if required.is_empty() {
        json!({"anyOf": [body, {"type": "null"}]})
    } else {
        body
    };
    let key = format!("^{}(@[0-9][0-9.]*)?$", contract.name);
    json!({
        "type": "object",
        "description": contract.description.clone().unwrap_or_else(|| contract.name.clone()),
        "patternProperties": {key: body},
        "additionalProperties": false,
        "minProperties": 1,
        "maxProperties": 1
    })
}

/// The schema of each input and parameter, and which are required.
fn arguments(contract: &Contract) -> (Map<String, Value>, Vec<String>) {
    let mut properties = options();
    let mut required = Vec::new();
    for (name, port) in &contract.inputs {
        let description = (port.description.clone()).unwrap_or_else(|| {
            format!(
                "Input ({}): a value reference like `country.code`",
                port.kind
            )
        });
        // An input that takes a list may also be a list of references.
        let schema = if port.kind.accepts(crate::contract::ValueType::List) {
            json!({"anyOf": [{"type": "string"}, {"type": "array", "items": {"type": "string"}}],
                   "description": description})
        } else {
            json!({"type": "string", "description": description})
        };
        properties.insert(name.clone(), schema);
        if !port.optional {
            required.push(name.clone());
        }
    }
    for (name, param) in &contract.params {
        let mut schema = param.kind.schema();
        if param.dynamic {
            schema = json!({"anyOf": [schema, {"type": "string", "pattern": "\\$\\{"}]});
        }
        if let (Some(object), Some(text)) = (schema.as_object_mut(), &param.description) {
            object.insert("description".into(), json!(text));
        }
        properties.insert(name.clone(), schema);
        if param.required() {
            required.push(name.clone());
        }
    }
    (properties, required)
}

/// What every step may set besides inputs and parameters.
fn options() -> Map<String, Value> {
    let mut options = Map::new();
    options.insert("name".into(), json!({"type": "string", "pattern": "^[a-z][a-z0-9_]*$", "description": "The value's name (default: the block name)"}));
    options.insert(
        "if".into(),
        json!({"type": "string", "description": "Condition; when false the value is null"}),
    );
    options.insert("timeoutMs".into(), json!({"type": "integer", "minimum": 0}));
    options.insert(
        "onError".into(),
        json!({"description": "fail, skip or {fallback: value}"}),
    );
    options.insert("part".into(), json!({"type": "string"}));
    options.insert(
        "after".into(),
        json!({"type": "array", "items": {"type": "string"}, "description": "Earlier steps this one waits for"}),
    );
    options.insert(
        "with".into(),
        json!({"type": "object", "description": "Arguments passed to the block as they are, also those named like a step setting (`name`, `if`, `part`)"}),
    );
    options.insert(
        "authoredAt".into(),
        json!({"type": "string", "description": "Where a compiler took the step from"}),
    );
    options
}
