//! Text bodies (`bodyText`, e.g. a SOAP envelope) and who sets the
//! content type: a `Content-Type` header wins over the default, and only
//! one is sent.

use axum::Router;
use axum::http::HeaderMap;
use decyra_sdk::Scripts;
use serde_json::{Value, json};

use super::{SECOND, call, compile, connect};

/// Answers every request with its content types and its body, as JSON.
async fn mirror() -> String {
    let app = Router::new().fallback(|headers: HeaderMap, body: String| async move {
        let types: Vec<String> = headers
            .get_all("content-type")
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_owned))
            .collect();
        axum::Json(json!({"types": types, "body": body}))
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

#[tokio::test]
async fn body_text_goes_unchanged_with_a_text_type() {
    let api = connect(json!({"baseUrl": mirror().await})).await;
    let xml = "<a x=\"1\">&amp;</a>";
    let node = json!({"method": "POST", "path": "soap", "bodyText": "${event.xml}"});
    let out = call(&api, node, json!({"xml": xml}), SECOND).await.unwrap();
    assert_eq!(
        out["body"],
        json!({"types": ["text/plain; charset=utf-8"], "body": xml})
    );
}

#[tokio::test]
async fn a_content_type_header_wins_and_is_sent_once() {
    let api = connect(json!({"baseUrl": mirror().await})).await;
    let soap = "text/xml; charset=utf-8";
    let node = json!({
        "method": "POST",
        "bodyText": "<e/>",
        "headers": {"Content-Type": soap, "SOAPAction": "\"urn:check\""},
    });
    let out = call(&api, node, json!({}), SECOND).await.unwrap();
    assert_eq!(out["body"]["types"], json!([soap]));
    // The same for JSON, which before sent its own type as well.
    let node = json!({
        "method": "POST",
        "body": {"a": 1},
        "headers": {"content-type": "application/vnd.example+json"},
    });
    let out = call(&api, node, json!({}), SECOND).await.unwrap();
    assert_eq!(
        out["body"]["types"],
        json!(["application/vnd.example+json"])
    );
    let typed =
        connect(json!({"baseUrl": mirror().await, "headers": {"Content-Type": soap}})).await;
    let node = json!({"method": "POST", "bodyText": "<e/>"});
    let out = call(&typed, node, json!({}), SECOND).await.unwrap();
    assert_eq!(out["body"]["types"], json!([soap]), "the datasource's type");
}

#[tokio::test]
async fn body_text_must_be_text_and_excludes_body() {
    let api = connect(json!({"baseUrl": mirror().await})).await;
    let node = json!({"method": "POST", "bodyText": "${event.n}"});
    let error = call(&api, node, json!({"n": 5}), SECOND).await.unwrap_err();
    assert_eq!(error, "bodyText must be a text");
    let both = json!({"method": "POST", "body": {}, "bodyText": "x"});
    let Err(error) = compile(&Scripts::new(), &api, both) else {
        panic!("both bodies loaded");
    };
    assert_eq!(error, "give either body or bodyText");
    let out: Value = call(&api, json!({"method": "GET"}), json!({}), SECOND)
        .await
        .unwrap();
    assert_eq!(out["body"]["types"], json!([]), "no body, no type");
}
