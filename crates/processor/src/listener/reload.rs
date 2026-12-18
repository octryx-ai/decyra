//! Renewed certificate material under the same names, e.g. cert-manager
//! rewriting the mounted secret: the active revision's certificate, key and
//! client CAs are read again every `DECYRA_TLS_RELOAD_SECONDS`. New
//! connections take the new material; open ones keep theirs. Material that
//! does not build (no PEM, key and certificate do not fit) is not taken:
//! the old stays, with a warning that names the problem, never the value.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use arc_swap::ArcSwap;
use decyra_model::listener::TlsSpec;
use serde_json::{Map, Value};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::metrics::Reload;
use crate::runtime::Runtime;
use crate::secrets::Secrets;

/// The TLS side of a `Listener`: the acceptor for new connections and what
/// it was built from.
pub struct Tls {
    spec: TlsSpec,
    http2: bool,
    current: ArcSwap<Active>,
}

struct Active {
    acceptor: TlsAcceptor,
    /// SHA-256 over the PEM texts, so unchanged material is not rebuilt.
    digest: Vec<u8>,
}

impl Tls {
    pub(super) fn new(spec: TlsSpec, http2: bool, secrets: &Secrets) -> Result<Self> {
        let pem = super::material(&spec, secrets)?;
        let active = Active {
            acceptor: super::acceptor(&spec, http2, &pem)?,
            digest: digest(&pem),
        };
        Ok(Self {
            spec,
            http2,
            current: ArcSwap::from_pointee(active),
        })
    }

    /// The acceptor for a new connection.
    pub fn acceptor(&self) -> TlsAcceptor {
        self.current.load().acceptor.clone()
    }

    /// Reads the material again and takes it when it changed and builds:
    /// `renewed` or `unchanged`; an error keeps the current one.
    fn reload(&self, secrets: &Secrets) -> Result<&'static str> {
        let pem = super::material(&self.spec, secrets)?;
        let digest = digest(&pem);
        if digest == self.current.load().digest {
            return Ok("unchanged");
        }
        let acceptor = super::acceptor(&self.spec, self.http2, &pem)?;
        self.current.store(Arc::new(Active { acceptor, digest }));
        Ok("renewed")
    }
}

fn digest(pem: &Map<String, Value>) -> Vec<u8> {
    let mut context = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    for field in ["cert", "key", "clientCa"] {
        let text = pem.get(field).and_then(Value::as_str).unwrap_or_default();
        context.update(&(text.len() as u64).to_be_bytes());
        context.update(text.as_bytes());
    }
    context.finish().as_ref().to_vec()
}

/// Every `every` until `stop`: the active revision's TLS material read
/// again, counted in `decyra_tls_reload_total{result}` (`renewed`,
/// `unchanged`, `rejected`).
pub(super) async fn run(rt: Arc<Runtime>, every: Duration, stop: CancellationToken) {
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(every) => {}
        }
        let Some(revision) = rt.current().filter(|r| r.serving.tls.is_some()) else {
            continue;
        };
        let secrets = rt.secrets();
        // Reads files: off the request threads.
        let checked = tokio::task::spawn_blocking(move || {
            (revision.serving.tls.as_ref()).map(|tls| tls.reload(&secrets))
        })
        .await;
        let result = match checked {
            Ok(Some(Ok(result))) => result,
            Ok(Some(Err(e))) => {
                warn!(
                    error = format!("{e:#}"),
                    "tls material rejected; keeping the current one"
                );
                "rejected"
            }
            Ok(None) | Err(_) => continue,
        };
        if result == "renewed" {
            info!("tls material renewed; new connections use it");
        }
        rt.metrics
            .tls_reloads
            .get_or_create(&Reload { result })
            .inc();
    }
}
