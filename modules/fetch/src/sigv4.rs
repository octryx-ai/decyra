//! AWS Signature V4 per request. Credentials come from the default AWS chain
//! (as for the AWS SDK modules) and are reused until shortly before expiry.

use std::time::{Duration, SystemTime};

use aws_credential_types::Credentials;
use aws_credential_types::provider::{ProvideCredentials, SharedCredentialsProvider};
use aws_sigv4::http_request::{
    PayloadChecksumKind, SignableBody, SignableRequest, SigningInstructions, SigningParams,
    SigningSettings, sign,
};
use aws_sigv4::sign::v4;
use reqwest::header::{HeaderName, HeaderValue};
use tokio::sync::Mutex;

/// Credentials this close to expiry are fetched again.
const RENEW_BEFORE: Duration = Duration::from_secs(300);

pub(crate) struct Signer {
    region: String,
    service: String,
    provider: SharedCredentialsProvider,
    cached: Mutex<Option<Credentials>>,
}

impl Signer {
    /// A signer on the default chain; fails when it yields no credentials.
    pub async fn from_chain(region: String, service: String) -> Result<Self, String> {
        let config = decyra_aws::config(Some(&region), None).await;
        let provider = config
            .credentials_provider()
            .ok_or("awsSigV4: no AWS credentials provider")?;
        let signer = Self::new(region, service, provider);
        signer.credentials().await?;
        Ok(signer)
    }

    pub fn new(region: String, service: String, provider: SharedCredentialsProvider) -> Self {
        Self {
            region,
            service,
            provider,
            cached: Mutex::new(None),
        }
    }

    async fn credentials(&self) -> Result<Credentials, String> {
        let mut cached = self.cached.lock().await;
        let renew = SystemTime::now() + RENEW_BEFORE;
        let valid = |c: &&Credentials| c.expiry().is_none_or(|at| at > renew);
        if let Some(credentials) = cached.as_ref().filter(valid) {
            return Ok(credentials.clone());
        }
        let credentials = self
            .provider
            .provide_credentials()
            .await
            .map_err(|e| format!("AWS credentials: {e}"))?;
        *cached = Some(credentials.clone());
        Ok(credentials)
    }

    /// Adds `Authorization` and `x-amz-date` (and a session token) to the
    /// finished request.
    pub async fn sign(&self, request: &mut reqwest::Request) -> Result<(), String> {
        let identity = self.credentials().await?.into();
        let mut settings = SigningSettings::default();
        // S3 wants the payload hash as a header too.
        if self.service == "s3" {
            settings.payload_checksum_kind = PayloadChecksumKind::XAmzSha256;
        }
        let params = v4::SigningParams::builder()
            .identity(&identity)
            .region(&self.region)
            .name(&self.service)
            .time(SystemTime::now())
            .settings(settings)
            .build()
            .map_err(|e| format!("SigV4: {e}"))?
            .into();
        let (headers, _) = instructions(request, &params)?.into_parts();
        for header in headers {
            let name = HeaderName::from_bytes(header.name().as_bytes());
            let value = HeaderValue::from_str(header.value());
            let (Ok(name), Ok(mut value)) = (name, value) else {
                return Err("SigV4: invalid signing header".into());
            };
            value.set_sensitive(header.sensitive());
            request.headers_mut().insert(name, value);
        }
        Ok(())
    }
}

/// The signature of `request`: its method, URL, headers and body.
fn instructions(
    request: &reqwest::Request,
    params: &SigningParams<'_>,
) -> Result<SigningInstructions, String> {
    let headers = request
        .headers()
        .iter()
        .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)));
    let body = request
        .body()
        .and_then(reqwest::Body::as_bytes)
        .unwrap_or_default();
    let url = request.url().as_str();
    let signable = SignableRequest::new(
        request.method().as_str(),
        url,
        headers,
        SignableBody::Bytes(body),
    )
    .map_err(|e| format!("SigV4: {e}"))?;
    let (instructions, _) = sign(signable, params)
        .map_err(|e| format!("SigV4: {e}"))?
        .into_parts();
    Ok(instructions)
}
