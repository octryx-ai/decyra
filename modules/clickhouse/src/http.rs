//! The HTTP client under the `ClickHouse` client: the same as the client's
//! own (HTTP/1, rustls on aws-lc with the system's root certificates,
//! TCP keepalive, idle connections kept 2 s), with names resolved through
//! the process cache (`decyra_sdk::dns`) instead of a blocking
//! `getaddrinfo` per new connection.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::dns::Name;
use hyper_util::rt::TokioExecutor;

/// The `ClickHouse` client's own values.
const TCP_KEEPALIVE: Duration = Duration::from_secs(60);
const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) fn client() -> Result<clickhouse::Client, String> {
    let mut connector = HttpConnector::new_with_resolver(CachedDns);
    connector.set_keepalive(Some(TCP_KEEPALIVE));
    connector.enforce_http(false);
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let https = hyper_rustls::HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(provider)
        .map_err(|e| format!("TLS roots: {e}"))?
        .https_or_http()
        .enable_http1()
        .wrap_connector(connector);
    let http = Client::builder(TokioExecutor::new())
        .pool_idle_timeout(POOL_IDLE_TIMEOUT)
        .build(https);
    Ok(clickhouse::Client::with_http_client(http))
}

/// Names through `decyra_sdk::dns`.
#[derive(Clone, Copy)]
struct CachedDns;

type Resolving = Pin<Box<dyn Future<Output = std::io::Result<Addresses>> + Send>>;
type Addresses = std::vec::IntoIter<SocketAddr>;

impl tower_service::Service<Name> for CachedDns {
    type Response = Addresses;
    type Error = std::io::Error;
    type Future = Resolving;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        Box::pin(async move {
            let found = decyra_sdk::dns::resolve_port(name.as_str(), 0).await?;
            Ok(found.into_iter())
        })
    }
}
