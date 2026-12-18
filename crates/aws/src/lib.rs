//! Shared AWS SDK configuration. Credentials come from the default chain.
//! Every client uses the SDK's own HTTPS client (rustls on aws-lc), with
//! names resolved through the process cache (`decyra_sdk::dns`) instead of
//! a blocking `getaddrinfo` per new connection. Every call is bounded:
//! connecting by 2 s, a whole operation (all attempts) by
//! `DECYRA_AWS_OPERATION_TIMEOUT_MS` (default 10 s), so a hanging endpoint
//! cannot hold a consumer or a job forever.

use std::sync::OnceLock;
use std::time::Duration;

use aws_config::timeout::TimeoutConfig;
use aws_config::{BehaviorVersion, Region, SdkConfig};
use aws_smithy_http_client::proxy::ProxyConfig;
use aws_smithy_http_client::tls::{Provider, rustls_provider::CryptoMode};
use aws_smithy_http_client::{Builder, ConnectorBuilder};
use aws_smithy_runtime_api::client::dns::{DnsFuture, ResolveDns, ResolveDnsError};
use aws_smithy_runtime_api::client::http::SharedHttpClient;

/// Time to open a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Connecting at most 2 s, and the whole operation at most `operation`.
pub fn timeouts(operation: Duration) -> TimeoutConfig {
    TimeoutConfig::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .operation_timeout(operation)
        .build()
}

/// `DECYRA_AWS_OPERATION_TIMEOUT_MS`, read once (default 10 000).
pub fn operation_timeout() -> Duration {
    static TIMEOUT: OnceLock<Duration> = OnceLock::new();
    *TIMEOUT.get_or_init(|| {
        let set = std::env::var("DECYRA_AWS_OPERATION_TIMEOUT_MS").ok();
        let millis = set.and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
        Duration::from_millis(millis)
    })
}

pub async fn config(region: Option<&str>, endpoint: Option<&str>) -> SdkConfig {
    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .http_client(http_client())
        .timeout_config(timeouts(operation_timeout()));
    if let Some(region) = region {
        loader = loader.region(Region::new(region.to_owned()));
    }
    if let Some(endpoint) = endpoint {
        loader = loader.endpoint_url(endpoint);
    }
    loader.load().await
}

/// The SDK's default HTTPS client (same TLS, proxy from the environment,
/// timeouts from the client config), with the cached resolver.
fn http_client() -> SharedHttpClient {
    Builder::new().build_with_connector_fn(|settings, components| {
        let mut builder =
            ConnectorBuilder::default().tls_provider(Provider::Rustls(CryptoMode::AwsLc));
        builder.set_connector_settings(settings.cloned());
        if let Some(components) = components {
            builder.set_sleep_impl(components.sleep_impl());
        }
        builder.set_proxy_config(Some(ProxyConfig::from_env()));
        builder.build_with_resolver(CachedDns)
    })
}

/// Names through `decyra_sdk::dns`.
#[derive(Debug, Clone, Copy)]
struct CachedDns;

impl ResolveDns for CachedDns {
    fn resolve_dns<'a>(&'a self, name: &'a str) -> DnsFuture<'a> {
        DnsFuture::new(async move {
            match decyra_sdk::dns::resolve(name).await {
                Ok(addresses) => Ok(addresses.to_vec()),
                Err(error) => Err(ResolveDnsError::new(error)),
            }
        })
    }
}

/// An S3 client; with an own `endpoint` (an S3-compatible store) in path
/// style, since such stores rarely resolve bucket subdomains. Only the
/// connection is bounded: an upload of a large file may take longer than
/// any fixed operation timeout.
#[cfg(feature = "s3")]
pub async fn s3(region: Option<&str>, endpoint: Option<&str>) -> aws_sdk_s3::Client {
    let config = config(region, endpoint).await;
    let connect = TimeoutConfig::builder().connect_timeout(CONNECT_TIMEOUT);
    let builder = aws_sdk_s3::config::Builder::from(&config)
        .timeout_config(connect.build())
        .force_path_style(endpoint.is_some());
    aws_sdk_s3::Client::from_conf(builder.build())
}
