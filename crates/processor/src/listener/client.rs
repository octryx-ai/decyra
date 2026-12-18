//! The verified client certificate of a connection as the pipeline sees it
//! (`meta.auth.client`): subject, alternative names and fingerprint.

use std::fmt::Write as _;
use std::net::IpAddr;
use std::sync::Arc;

use serde_json::{Value, json};
use x509_cert::Certificate;
use x509_cert::der::Decode;
use x509_cert::ext::pkix::SubjectAltName;
use x509_cert::ext::pkix::name::GeneralName;

/// Put on each request of a connection whose client presented a
/// certificate the verifier accepted.
#[derive(Clone)]
pub(crate) struct ClientCert(pub Arc<Value>);

impl ClientCert {
    /// `{subject, dns, uri, email, ip, sha256}` of a DER certificate; the
    /// verifier has accepted it, so it parses.
    pub(crate) fn of(der: &[u8]) -> Option<Self> {
        let cert = Certificate::from_der(der).ok()?;
        let tbs = &cert.tbs_certificate;
        let names =
            (tbs.get::<SubjectAltName>().ok().flatten()).map_or_else(Vec::new, |(_, n)| n.0);
        let pick = |want: fn(&GeneralName) -> Option<String>| -> Vec<String> {
            names.iter().filter_map(want).collect()
        };
        let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, der);
        let sha256 = digest.as_ref().iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        });
        Some(Self(Arc::new(json!({
            "subject": tbs.subject.to_string(),
            "dns": pick(|n| match n { GeneralName::DnsName(s) => Some(s.to_string()), _ => None }),
            "uri": pick(|n| match n {
                GeneralName::UniformResourceIdentifier(s) => Some(s.to_string()),
                _ => None,
            }),
            "email": pick(|n| match n { GeneralName::Rfc822Name(s) => Some(s.to_string()), _ => None }),
            "ip": pick(ip),
            "sha256": sha256,
        }))))
    }
}

fn ip(name: &GeneralName) -> Option<String> {
    let GeneralName::IpAddress(bytes) = name else {
        return None;
    };
    let address = match bytes.as_bytes() {
        &[a, b, c, d] => IpAddr::from([a, b, c, d]),
        other => IpAddr::from(<[u8; 16]>::try_from(other).ok()?),
    };
    Some(address.to_string())
}
