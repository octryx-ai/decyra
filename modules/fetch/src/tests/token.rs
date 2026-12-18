//! `clientCredentials`: one token for many calls, a new one after a 401 (the
//! call then goes once more), errors without the secret.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use decyra_sdk::{ConnectCx, DatasourceType};
use serde_json::{Value, json};

use super::{SECOND, call, connect};
use crate::EndpointType;

/// Basic of `rt-client:s3cret-value`.
const CLIENT: &str = "Basic cnQtY2xpZW50OnMzY3JldC12YWx1ZQ==";

#[derive(Default)]
struct Issuer {
    issued: Vec<String>,
    revoked: HashSet<String>,
    forms: Vec<String>,
    api_calls: usize,
}

type Answer = (StatusCode, axum::Json<Value>);

/// The token endpoint: a new token for the right client.
fn issue(s: &mut Issuer, headers: &HeaderMap, form: String, lifetime: u64) -> Answer {
    s.forms.push(form);
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(CLIENT) {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"error": "invalid_client"})),
        );
    }
    let token = format!("crt_{}", s.issued.len() + 1);
    s.issued.push(token.clone());
    let answer = json!({"access_token": token, "token_type": "Bearer", "expires_in": lifetime});
    (StatusCode::OK, axum::Json(answer))
}

/// The API: only an issued, unrevoked token.
fn serve(s: &mut Issuer, headers: &HeaderMap) -> Answer {
    s.api_calls += 1;
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok());
    let token = bearer.and_then(|b| b.strip_prefix("Bearer ")).unwrap_or("");
    if s.issued.iter().any(|t| t == token) && !s.revoked.contains(token) {
        (StatusCode::CREATED, axum::Json(json!({"token": token})))
    } else {
        (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"error": "invalid_token"})),
        )
    }
}

/// Token endpoint (`/oauth/token`) and an API (`/v1/...`) taking only live tokens.
async fn server(lifetime: u64) -> (String, Arc<Mutex<Issuer>>) {
    let state = Arc::new(Mutex::new(Issuer::default()));
    let (issuer, api) = (state.clone(), state.clone());
    let token = post(move |headers: HeaderMap, form: String| async move {
        issue(&mut issuer.lock().unwrap(), &headers, form, lifetime)
    });
    let app =
        Router::new()
            .route("/oauth/token", token)
            .fallback(move |headers: HeaderMap| async move {
                serve(&mut api.lock().unwrap(), &headers)
            });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (base, state)
}

fn config(base: &str, secret: &str) -> Value {
    json!({"baseUrl": format!("{base}/v1"), "auth": {"clientCredentials": {
        "tokenUrl": format!("{base}/oauth/token"), "clientId": "rt-client", "clientSecret": secret,
        "scope": "runtime:lists:write:Whitelist"}}})
}

fn write() -> Value {
    json!({"method": "POST", "path": "/api/runtime/list-entries/v1/Whitelist", "body": {"a": 1}})
}

#[tokio::test]
async fn one_token_serves_many_calls_and_a_401_fetches_a_new_one() {
    let (base, state) = server(300).await;
    let api = connect(config(&base, "s3cret-value")).await;
    for _ in 0..3 {
        let out = call(&api, write(), json!({}), SECOND).await.unwrap();
        assert_eq!(out["status"], 201);
        assert_eq!(out["body"]["token"], "crt_1");
    }
    {
        let s = state.lock().unwrap();
        assert_eq!(s.issued.len(), 1, "cached");
        assert_eq!(
            s.forms[0],
            "grant_type=client_credentials&scope=runtime%3Alists%3Awrite%3AWhitelist"
        );
    }
    // Revoked (secret rotated, client disabled): the call is refused once, then goes with a new token.
    state.lock().unwrap().revoked.insert("crt_1".into());
    let out = call(&api, write(), json!({}), SECOND).await.unwrap();
    assert_eq!(out["status"], 201);
    assert_eq!(out["body"]["token"], "crt_2");
    let s = state.lock().unwrap();
    assert_eq!((s.issued.len(), s.api_calls), (2, 5));
}

#[tokio::test]
async fn a_token_close_to_expiry_is_not_kept() {
    let (base, state) = server(20).await;
    let api = connect(config(&base, "s3cret-value")).await;
    for _ in 0..2 {
        assert_eq!(
            call(&api, write(), json!({}), SECOND).await.unwrap()["status"],
            201
        );
    }
    assert_eq!(state.lock().unwrap().issued.len(), 2);
}

#[tokio::test]
async fn a_refused_client_fails_the_call_without_showing_the_secret() {
    let (base, state) = server(300).await;
    let api = connect(config(&base, "wrong-secret-value")).await;
    let error = call(&api, write(), json!({}), SECOND).await.unwrap_err();
    assert!(error.contains("token: HTTP 401"), "{error}");
    assert!(!error.contains("wrong-secret-value"), "{error}");
    assert_eq!(
        state.lock().unwrap().api_calls,
        0,
        "the API is not called without a token"
    );
}

#[tokio::test]
async fn bad_client_credentials_configs_are_refused() {
    let cx = ConnectCx::new(&|_| None).named("api");
    for config in [
        json!({"baseUrl": "http://127.0.0.1:1/v1", "auth": {"clientCredentials": {
            "tokenUrl": "http://127.0.0.1:1/token?x=1", "clientId": "c", "clientSecret": "s"}}}),
        json!({"baseUrl": "http://127.0.0.1:1/v1", "auth": {"clientCredentials": {
            "tokenUrl": "ftp://127.0.0.1:1/token", "clientId": "c", "clientSecret": "s"}}}),
        json!({"baseUrl": "http://127.0.0.1:1/v1", "auth": {"clientCredentials": {
            "tokenUrl": "http://127.0.0.1:1/token", "clientId": "c:d", "clientSecret": "s"}}}),
        json!({"baseUrl": "http://127.0.0.1:1/v1", "headers": {"Authorization": "x"},
            "auth": {"clientCredentials": {"tokenUrl": "http://127.0.0.1:1/token", "clientId": "c", "clientSecret": "s"}}}),
    ] {
        let Value::Object(config) = config else {
            unreachable!()
        };
        assert!(EndpointType.connect(&config, &cx).await.is_err());
    }
}
