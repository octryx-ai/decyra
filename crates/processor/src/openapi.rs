//! The `OpenAPI` document of a revision's HTTP entrypoints: path and method,
//! path parameters, the request body (the route's JSON Schema, else the
//! input contract; neither when `names` or `set` change the keys first)
//! and the answers an entrypoint can give.

use decyra_sdk::HttpRoute;
use serde_json::{Map, Value, json};

use crate::target::Target;

/// The operation of one HTTP entrypoint.
pub(crate) fn operation(entrypoint: &str, route: &HttpRoute, target: &Target) -> Value {
    let mut operation = json!({
        "operationId": entrypoint,
        "responses": responses(route, target),
    });
    let parameters: Vec<Value> = (route.path.split('/'))
        .filter_map(|segment| segment.strip_prefix('{')?.strip_suffix('}'))
        .map(|name| json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}}))
        .collect();
    if !parameters.is_empty() {
        operation["parameters"] = json!(parameters);
    }
    // Schema and contract describe the keys after `names`, not what a caller sends.
    let body = (route.input_schema.clone())
        .or_else(|| (target.contract.as_ref()).map(crate::contract::Contract::schema))
        .filter(|_| target.names.is_none());
    if let Some(schema) = body {
        operation["requestBody"] =
            json!({"required": true, "content": {"application/json": {"schema": schema}}});
    }
    if route.authorizer.is_some() {
        operation["security"] = json!([{"bearer": []}]);
    }
    operation
}

fn responses(route: &HttpRoute, target: &Target) -> Map<String, Value> {
    let mut responses = Map::new();
    let mut add = |status: u16, text: &str| {
        let entry = responses.entry(status.to_string());
        entry.or_insert_with(|| json!({"description": text}));
    };
    add(
        target.respond_status.unwrap_or(200),
        "The pipeline's answer",
    );
    if let Some(fallback) = &target.fallback {
        let text = "The agreed fallback answer: the pipeline failed or missed its deadline";
        add(fallback.status, text);
    } else {
        add(500, "The pipeline failed");
        add(504, "The pipeline missed its deadline");
    }
    if !target.fallback.as_ref().is_some_and(|f| f.on_invalid_input) {
        add(400, "The body is not JSON or breaks the input contract");
    }
    if route.authorizer.is_some() {
        add(401, "The caller is not authorized");
    }
    responses
}

/// The document over every operation, by path and lower-case method.
pub(crate) fn document(paths: &Map<String, Value>) -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {"title": "Decyra entrypoints", "version": "1"},
        "paths": paths,
        "components": {"securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}}},
    })
}
