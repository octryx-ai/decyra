//! `Listener`: how the server's request port speaks HTTP — TLS with the
//! server's certificate, client certificates (mTLS), keep-alive and HTTP/2.
//! Without one the port speaks plain HTTP as always. The certificate
//! material never stands in the bundle: each PEM is a `${secret:…}` (the
//! key always) or `${setting:…}` reference the server resolves.
//!
//! ```yaml
//! apiVersion: decyra.io/v1alpha1
//! kind: Listener
//! metadata: {name: payments}
//! spec:
//!   tls: {cert: "${setting:tls-cert}", key: "${secret:tls-key}",
//!         clientCa: "${setting:client-ca}", clientAuth: required}
//!   keepAlive: {enabled: true, idleSeconds: 60}
//!   http2: true
//!   maxParallel: 200
//! ```

use serde::Deserialize;

use crate::Resource;
use crate::bundle::Bundle;
use crate::diagnostic::{Code, Diagnostic};
use crate::listuse::located;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ListenerSpec {
    /// HTTPS on the request port; without it plain HTTP.
    #[serde(default)]
    pub tls: Option<TlsSpec>,
    /// HTTP/1.1 keep-alive; on without an idle limit by default.
    #[serde(default)]
    pub keep_alive: KeepAlive,
    /// HTTP/2 besides HTTP/1.1 (ALPN `h2` over TLS, prior knowledge in plain).
    #[serde(default = "yes")]
    pub http2: bool,
    /// Requests to entrypoints in progress at once; beyond, a request is
    /// answered at once with its fallback (else 503). Unlimited without.
    #[serde(default)]
    pub max_parallel: Option<u32>,
    /// The request port when `DECYRA_LISTEN` is not set (read at start).
    #[serde(default)]
    pub port: Option<std::num::NonZeroU16>,
    /// The admin port when `DECYRA_ADMIN_LISTEN` is not set (read at start).
    #[serde(default)]
    pub admin_port: Option<std::num::NonZeroU16>,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TlsSpec {
    /// The server's certificate chain (PEM), leaf first: `${secret:…}` or `${setting:…}`.
    pub cert: String,
    /// The server's private key (PEM): `${secret:…}`.
    pub key: String,
    /// CA certificates (PEM) that client certificates must chain to;
    /// `${secret:…}` or `${setting:…}`. Turns on client certificates.
    #[serde(default)]
    pub client_ca: Option<String>,
    /// With `clientCa`: whether a client must present a certificate (`required`, default).
    #[serde(default)]
    pub client_auth: Option<ClientAuth>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ClientAuth {
    /// A connection without a valid client certificate is refused.
    Required,
    /// A client certificate is checked when one is presented.
    Optional,
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct KeepAlive {
    /// `false`: each HTTP/1.1 connection closes after its response.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Closes an HTTP/1.1 connection that waits this long for its next request.
    #[serde(default)]
    pub idle_seconds: Option<u64>,
}

impl Default for KeepAlive {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_seconds: None,
        }
    }
}

fn yes() -> bool {
    true
}

impl Bundle {
    /// The bundle's `Listener`, if it has one (at most one once validated).
    pub fn listener(&self) -> Option<&Resource<ListenerSpec>> {
        self.listeners.values().next()
    }
}

/// At most one `Listener`; certificate material only as references, the
/// key only as a secret; `clientAuth` only with `clientCa`.
pub(crate) fn check(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    let mut listeners = bundle.listeners.values();
    let Some(first) = listeners.next() else {
        return;
    };
    for other in listeners {
        let message = format!("only one Listener per bundle, found also {}", first.origin);
        let at = "metadata.name";
        diagnostics.push(located(bundle, Code::Duplicate, &other.origin, at, message));
    }
    let origin = &first.origin;
    let mut refuse = |field: &str, message: String| {
        diagnostics.push(located(bundle, Code::Spec, origin, field, message));
    };
    let spec = &first.spec;
    if let Some(tls) = &spec.tls {
        tls_problems(tls, &mut refuse);
    }
    if spec.keep_alive.idle_seconds == Some(0) {
        refuse("spec.keepAlive.idleSeconds", "expected at least 1".into());
    }
    if spec.max_parallel == Some(0) {
        refuse("spec.maxParallel", "expected at least 1".into());
    }
    if !spec.keep_alive.enabled && spec.keep_alive.idle_seconds.is_some() {
        let message = "idleSeconds only with keep-alive enabled".into();
        refuse("spec.keepAlive.idleSeconds", message);
    }
}

fn tls_problems(tls: &TlsSpec, refuse: &mut impl FnMut(&str, String)) {
    let pem = [
        ("cert", Some(&tls.cert), false),
        ("key", Some(&tls.key), true),
        ("clientCa", tls.client_ca.as_ref(), false),
    ];
    for (field, value, secret_only) in pem {
        let Some(value) = value else { continue };
        if !reference(value, secret_only) {
            let wanted = if secret_only {
                "a ${secret:name} reference"
            } else {
                "a ${secret:name} or ${setting:name} reference"
            };
            let message = format!("{field}: expected {wanted}, never the PEM itself");
            refuse(&format!("spec.tls.{field}"), message);
        }
    }
    if tls.client_auth.is_some() && tls.client_ca.is_none() {
        let message = "clientAuth only with clientCa".into();
        refuse("spec.tls.clientAuth", message);
    }
}

/// The whole value is one `${secret:name}` (or `${setting:name}`) reference.
fn reference(value: &str, secret_only: bool) -> bool {
    let opens: &[&str] = if secret_only {
        &["${secret:"]
    } else {
        &["${secret:", "${setting:"]
    };
    opens.iter().any(|open| {
        value
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix('}'))
            .is_some_and(|name| !name.is_empty() && !name.contains(['}', '$']))
    })
}
