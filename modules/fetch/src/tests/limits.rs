//! Larger bodies when a node allows them, retries for idempotent calls,
//! and the payload hash S3 wants in the signature.

use std::sync::Arc;

use aws_credential_types::Credentials;
use aws_credential_types::provider::SharedCredentialsProvider;
use decyra_sdk::{Connection, Scripts};
use reqwest::header::HeaderMap;
use serde_json::json;

use super::{SECOND, call, compile, connect, named, server};
use crate::endpoint::Endpoint;
use crate::sigv4::Signer;

#[tokio::test]
async fn a_node_may_allow_larger_bodies() {
    let api = connect(json!({"baseUrl": server().await})).await;
    let small = call(
        &api,
        json!({"method": "GET", "path": "big"}),
        json!({}),
        SECOND,
    )
    .await;
    assert!(small.unwrap_err().contains("maxBytes"));
    let node = json!({"method": "GET", "path": "big", "maxBytes": 4 << 20});
    let out = call(&api, node, json!({}), SECOND).await.unwrap();
    assert_eq!(out["body"].as_str().map(str::len), Some(2 << 20));
    let scripts = Scripts::new();
    let huge = json!({"method": "GET", "maxBytes": 512 << 20});
    assert!(compile(&scripts, &api, huge).is_err());
}

#[tokio::test]
async fn idempotent_calls_are_tried_again() {
    let api = connect(json!({"baseUrl": server().await})).await;
    let once = call(
        &api,
        json!({"method": "GET", "path": "flaky"}),
        json!({}),
        SECOND,
    )
    .await;
    assert!(once.unwrap_err().contains("503"), "no retries by default");
    let node = json!({"method": "GET", "path": "flaky", "retries": 2});
    let out = call(&api, node, json!({}), 5 * SECOND).await.unwrap();
    assert_eq!(out["body"], "fine");
    let scripts = Scripts::new();
    let post = json!({"method": "POST", "path": "flaky", "retries": 1});
    let refused = compile(&scripts, &api, post).err();
    assert!(refused.is_some_and(|e| e.contains("GET, PUT or DELETE")));
}

#[tokio::test]
async fn s3_requests_sign_the_payload_hash() {
    let credentials = Credentials::new("local", "local", None, None, "test");
    let signer = Signer::new(
        "eu-central-1".into(),
        "s3".into(),
        SharedCredentialsProvider::new(credentials),
    );
    let endpoint = Endpoint::new(&server().await, SECOND, HeaderMap::new(), Some(signer)).unwrap();
    let api = named(Connection {
        native: vec![Arc::new(endpoint)],
        ..Connection::default()
    });
    let out = call(
        &api,
        json!({"method": "PUT", "path": "x", "body": {"a": 1}}),
        json!({}),
        SECOND,
    )
    .await
    .unwrap();
    let authorization = out["body"]["authorization"].as_str().unwrap();
    assert!(
        authorization.contains("x-amz-content-sha256"),
        "{authorization}"
    );
    assert_eq!(
        out["body"]["amzSha"].as_str().map(str::len),
        Some(64),
        "hex SHA-256 of the body"
    );
}
