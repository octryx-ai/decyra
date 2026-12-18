//! How the request port speaks HTTP, from the active revision's `Listener`:
//! TLS with the server's certificate and, with `clientCa`, client
//! certificates; keep-alive and HTTP/2. Each new connection takes what the
//! revision active when it arrives says, so a release with a new
//! certificate, or one that turns TLS on or off, applies to the next
//! connection without a restart; open connections keep theirs. Renewed
//! material under the same names is re-read in the background (`reload`).
//! Before the first revision the port speaks plain HTTP (only probes and
//! 503 then).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use decyra_model::Bundle;
use decyra_model::listener::{ClientAuth, TlsSpec};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use serde_json::{Map, Value, json};

use crate::secrets::Secrets;

mod accept;
mod client;
mod reload;

pub use accept::serve;
pub(crate) use client::ClientCert;
pub use reload::Tls;

/// What a connection is served with.
pub struct Serving {
    pub tls: Option<Tls>,
    pub keep_alive: bool,
    /// HTTP/1.1: closes a connection that waits this long for a request.
    pub idle: Option<Duration>,
    pub http2: bool,
    /// Entrypoint requests in progress at once (`maxParallel`).
    pub max_parallel: Option<usize>,
}

impl Default for Serving {
    /// Plain HTTP/1.1 and HTTP/2 with keep-alive and no idle limit: what
    /// the port did before there was a `Listener`.
    fn default() -> Self {
        Self {
            tls: None,
            keep_alive: true,
            idle: None,
            http2: true,
            max_parallel: None,
        }
    }
}

impl Serving {
    /// From the bundle's `Listener` (the default without one); its
    /// references resolve here, so a missing secret rejects the revision.
    pub(crate) fn of(bundle: &Bundle, secrets: &Secrets) -> Result<Arc<Self>> {
        let Some(listener) = bundle.listener() else {
            return Ok(Arc::default());
        };
        let spec = &listener.spec;
        let tls = (spec.tls.as_ref())
            .map(|tls| Tls::new(tls.clone(), spec.http2, secrets))
            .transpose()
            .map_err(|e| anyhow!("Listener '{}': {e}", listener.name))?;
        Ok(Arc::new(Self {
            tls,
            keep_alive: spec.keep_alive.enabled,
            idle: spec.keep_alive.idle_seconds.map(Duration::from_secs),
            http2: spec.http2,
            max_parallel: spec.max_parallel.map(|n| n as usize),
        }))
    }
}

/// The PEM texts of `cert`, `key` and `clientCa` as the secrets and
/// settings hold them now.
fn material(tls: &TlsSpec, secrets: &Secrets) -> Result<Map<String, Value>> {
    let refs = json!({"cert": tls.cert, "key": tls.key, "clientCa": tls.client_ca});
    secrets
        .resolve(refs.as_object().unwrap_or(&Map::new()))
        .map_err(|e| anyhow!("tls: {e}"))
}

/// The rustls server configuration (aws-lc, like every TLS client of the
/// binary) for the resolved certificate material.
fn acceptor(
    tls: &TlsSpec,
    http2: bool,
    pem: &Map<String, Value>,
) -> Result<tokio_rustls::TlsAcceptor> {
    let text = |key: &str| pem.get(key).and_then(Value::as_str).unwrap_or_default();
    let certs = certificates("cert", text("cert"))?;
    let key = PrivateKeyDer::from_pem_slice(text("key").as_bytes())
        .map_err(|e| anyhow!("tls.key: no PEM private key ({e})"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?;
    let builder = match &tls.client_ca {
        None => builder.with_no_client_auth(),
        Some(_) => builder.with_client_cert_verifier(verifier(tls, text("clientCa"), provider)?),
    };
    let mut config = builder
        .with_single_cert(certs, key)
        .map_err(|e| anyhow!("tls: certificate and key do not fit ({e})"))?;
    config.alpn_protocols = if http2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

/// Client certificates must chain to the CAs of `clientCa`; with
/// `clientAuth: optional` a client may also present none.
fn verifier(
    tls: &TlsSpec,
    pem: &str,
    provider: Arc<rustls::crypto::CryptoProvider>,
) -> Result<Arc<dyn rustls::server::danger::ClientCertVerifier>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(certificates("clientCa", pem)?);
    let verifier = WebPkiClientVerifier::builder_with_provider(roots.into(), provider);
    let verifier = match tls.client_auth.unwrap_or(ClientAuth::Required) {
        ClientAuth::Required => verifier,
        ClientAuth::Optional => verifier.allow_unauthenticated(),
    };
    verifier.build().map_err(|e| anyhow!("tls.clientCa: {e}"))
}

/// The certificates of a PEM text; at least one, and nothing else broken.
fn certificates(field: &str, pem: &str) -> Result<Vec<CertificateDer<'static>>> {
    let certs = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow!("tls.{field}: not PEM certificates ({e})"))?;
    if certs.is_empty() {
        return Err(anyhow!("tls.{field}: no -----BEGIN CERTIFICATE----- block"));
    }
    Ok(certs)
}
