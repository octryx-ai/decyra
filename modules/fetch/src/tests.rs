//! Calls against a local stand-in API: what arrives there and what fails.

mod limits;
mod text;
mod token;

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_credential_types::Credentials;
use aws_credential_types::provider::SharedCredentialsProvider;
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::routing::get;
use decyra_sdk::{
    CompileCx, ConnectCx, Connection, Connections, DatasourceType, Eval, Node, NodeType, Scripts,
};
use serde_json::{Value, json};

use crate::EndpointType;
use crate::endpoint::Endpoint;
use crate::node::HttpCallType;
use crate::sigv4::Signer;

const SECOND: Duration = Duration::from_secs(1);

/// What arrived: method, path, query, some headers and the body.
async fn echo(method: Method, uri: Uri, headers: HeaderMap, body: String) -> axum::Json<Value> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    axum::Json(json!({
        "method": method.as_str(),
        "path": uri.path(),
        "query": uri.query(),
        "authorization": header("authorization"),
        "amzDate": header("x-amz-date"),
        "amzSha": header("x-amz-content-sha256"),
        "apiKey": header("x-api-key"),
        "trace": header("x-trace"),
        "contentType": header("content-type"),
        "body": body,
    }))
}

/// 1.5 MiB in chunks, without a length up front.
fn stream() -> Body {
    let chunks = (0..3).map(|_| Ok::<_, std::io::Error>(vec![b'x'; 1 << 19]));
    Body::from_stream(futures_util::stream::iter(chunks))
}

/// The stand-in API; returns its base URL.
async fn server() -> String {
    let slow = || async {
        tokio::time::sleep(5 * SECOND).await;
        "late"
    };
    let fail = || async { (StatusCode::SERVICE_UNAVAILABLE, "x".repeat(500)) };
    // Busy twice, then fine, over and over.
    let tries = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let flaky = move || {
        let n = tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async move {
            if n % 3 < 2 {
                (StatusCode::SERVICE_UNAVAILABLE, "busy")
            } else {
                (StatusCode::OK, "fine")
            }
        }
    };
    let app = Router::new()
        .route("/v1/slow", get(slow))
        .route("/v1/fail", get(fail))
        .route("/v1/flaky", get(flaky))
        .route("/v1/big", get(|| async { "x".repeat(2 << 20) }))
        .route("/v1/stream", get(|| async { stream() }))
        .fallback(echo);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

fn named(connection: Connection) -> Connections {
    let mut connections = Connections::default();
    connections.insert("api", connection);
    connections
}

/// The datasource `api` of type `endpoint`.
async fn connect(config: Value) -> Connections {
    connect_labelled(config, "api").await
}

/// The datasource `api`, its series labelled `label`: a test that reads a
/// process-wide counter gets one no other test of the process touches.
async fn connect_labelled(config: Value, label: &str) -> Connections {
    let Value::Object(config) = config else {
        panic!("config is not an object")
    };
    let cx = ConnectCx::new(&|_| None).named(label);
    named(EndpointType.connect(&config, &cx).await.unwrap())
}

fn compile(scripts: &Scripts, api: &Connections, node: Value) -> Result<Box<dyn Node>, String> {
    let Value::Object(mut config) = node else {
        panic!("node is not an object")
    };
    config.insert("datasourceRef".into(), json!("api"));
    HttpCallType.compile(
        &config,
        &mut CompileCx::new(scripts, api, &|_| None, &|_| None),
    )
}

/// Compiles an `http_call` on `api` and runs it for `event` within `budget`.
async fn call(
    api: &Connections,
    node: Value,
    event: Value,
    budget: Duration,
) -> Result<Value, String> {
    let scripts = Scripts::new();
    let node = compile(&scripts, api, node)?;
    let scope = decyra_sdk::scope(&json!({"event": event}))?;
    node.run(&mut Eval::new(&scripts, scope, Instant::now() + budget))
        .await
}

#[tokio::test]
async fn get_sends_path_query_and_headers() {
    let api = connect(json!({"baseUrl": server().await, "headers": {"x-api-key": "k1"}})).await;
    let node = json!({
        "method": "GET",
        "path": "/items/${event.id}",
        "query": {"a": 1, "b": "${event.b}", "skip": null},
        "headers": {"x-trace": "${event.trace}", "x-api-key": "from-node"},
    });
    let event = json!({"id": 7, "b": "x", "trace": "t1"});
    let out = call(&api, node, event, SECOND).await.unwrap();
    assert_eq!(out["status"], 200);
    let body = &out["body"];
    assert_eq!(body["method"], "GET");
    assert_eq!(body["path"], "/v1/items/7");
    assert_eq!(body["query"], "a=1&b=x");
    assert_eq!(body["trace"], "t1");
    // The datasource's header wins over the node's.
    assert_eq!(body["apiKey"], "k1");
    assert_eq!(body["contentType"], Value::Null);
}

#[tokio::test]
async fn post_sends_json_with_bearer_or_basic_auth() {
    let base = server().await;
    for (auth, expected) in [
        (json!({"bearer": "tok"}), "Bearer tok"),
        (
            json!({"basic": {"user": "local", "password": "pw"}}),
            "Basic bG9jYWw6cHc=",
        ),
    ] {
        let api = connect(json!({"baseUrl": base, "auth": auth})).await;
        let body = json!({"amount": "${event.amount}", "tag": "a"});
        let node = json!({"method": "POST", "path": "orders", "body": body});
        let out = call(&api, node, json!({"amount": 5}), SECOND)
            .await
            .unwrap();
        let echoed = &out["body"];
        assert_eq!(echoed["method"], "POST");
        assert_eq!(echoed["authorization"], expected);
        assert_eq!(echoed["contentType"], "application/json");
        let sent: Value = serde_json::from_str(echoed["body"].as_str().unwrap()).unwrap();
        assert_eq!(sent, json!({"amount": 5, "tag": "a"}));
    }
}

#[tokio::test]
async fn sigv4_signs_the_request() {
    let credentials = Credentials::new("local", "local", None, None, "test");
    let provider = SharedCredentialsProvider::new(credentials);
    let signer = Signer::new("eu-central-1".into(), "execute-api".into(), provider);
    let headers = HeaderMap::new();
    let endpoint = Endpoint::new(&server().await, SECOND, headers, Some(signer)).unwrap();
    let api = named(Connection {
        native: vec![Arc::new(endpoint)],
        ..Connection::default()
    });
    let node = json!({"method": "POST", "path": "x", "body": {"a": 1}});
    let out = call(&api, node, json!({}), SECOND).await.unwrap();
    let authorization = out["body"]["authorization"].as_str().unwrap();
    for part in [
        "AWS4-HMAC-SHA256 Credential=local/",
        "/eu-central-1/execute-api/aws4_request",
        "SignedHeaders=content-type;host;x-amz-date",
        "Signature=",
    ] {
        assert!(authorization.contains(part), "{authorization}");
    }
    assert!(out["body"]["amzDate"].is_string());
}

#[tokio::test]
async fn paths_cannot_leave_the_base_url() {
    let api = connect(json!({"baseUrl": server().await})).await;
    let scripts = Scripts::new();
    for path in ["http://elsewhere.example/x", "//elsewhere.example/x"] {
        let Err(error) = compile(&scripts, &api, json!({"method": "GET", "path": path})) else {
            panic!("{path} loaded");
        };
        assert!(error.contains("relative to baseUrl"), "{error}");
    }
    for (path, reason) in [
        ("http://elsewhere.example/x", "relative to baseUrl"),
        ("../admin", "below baseUrl"),
    ] {
        let node = json!({"method": "GET", "path": "${event.path}"});
        let error = call(&api, node, json!({"path": path}), SECOND)
            .await
            .unwrap_err();
        assert!(error.contains(reason), "{error}");
    }
}

#[tokio::test]
async fn slow_replies_end_at_the_deadline_or_timeout() {
    let base = server().await;
    let node = json!({"method": "GET", "path": "slow"});
    let started = Instant::now();
    let api = connect(json!({"baseUrl": base})).await;
    let budget = Duration::from_millis(200);
    let error = call(&api, node.clone(), json!({}), budget)
        .await
        .unwrap_err();
    assert_eq!(error, "node deadline exceeded");
    let short = connect(json!({"baseUrl": base, "timeoutMillis": 100})).await;
    let error = call(&short, node, json!({}), SECOND).await.unwrap_err();
    assert_eq!(error, "no reply within 100 ms");
    assert!(started.elapsed() < SECOND, "{:?}", started.elapsed());
    let timeouts =
        r#"decyra_dependency_errors_total{datasource="api",operation="GET",code="timeout"} 2"#;
    assert!(decyra_sdk::ops::text().lines().any(|l| l == timeouts));
}

#[tokio::test]
async fn unexpected_status_fails_with_a_short_reason() {
    // `idempotent_calls_are_tried_again` also counts 503s, in the same process under `cargo test`.
    let api = connect_labelled(json!({"baseUrl": server().await}), "api-status").await;
    let node = json!({"method": "GET", "path": "fail"});
    let error = call(&api, node, json!({}), SECOND).await.unwrap_err();
    let start = "x".repeat(200);
    assert_eq!(
        error,
        format!("unexpected HTTP 503 Service Unavailable: {start}")
    );
    let accepted = json!({"method": "GET", "path": "fail", "expect": [503]});
    let out = call(&api, accepted, json!({}), SECOND).await.unwrap();
    assert_eq!(out, json!({"status": 503, "body": "x".repeat(500)}));
    let errors = r#"decyra_dependency_errors_total{datasource="api-status",operation="GET",code="http_503"} 2"#;
    assert!(decyra_sdk::ops::text().lines().any(|l| l == errors));
}

#[tokio::test]
async fn oversized_bodies_are_refused() {
    let api = connect(json!({"baseUrl": server().await})).await;
    // `big` announces its length, `stream` comes in chunks.
    for path in ["big", "stream"] {
        let node = json!({"method": "GET", "path": path});
        let error = call(&api, node, json!({}), SECOND).await.unwrap_err();
        assert_eq!(
            error,
            "HTTP 200 OK: response body larger than 1048576 bytes (maxBytes)"
        );
    }
}
