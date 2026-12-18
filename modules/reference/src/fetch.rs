//! Where reference data comes from and goes to: an HTTP(S) URL or an S3
//! object. Locations in a pointer may be relative to the pointer.

use std::fmt;

use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use decyra_sdk::ops::timed;
use reqwest::StatusCode;
use reqwest::header::{ETAG, IF_NONE_MATCH};

/// A fetchable location.
pub(crate) enum Location {
    Http(reqwest::Url),
    S3 { bucket: String, key: String },
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(url) => write!(f, "{url}"),
            Self::S3 { bucket, key } => write!(f, "s3://{bucket}/{key}"),
        }
    }
}

impl Location {
    pub fn parse(text: &str) -> Result<Self, String> {
        if let Some(rest) = text.strip_prefix("s3://") {
            let (bucket, key) = rest.split_once('/').ok_or("s3 location needs bucket/key")?;
            return Ok(Self::S3 {
                bucket: bucket.to_owned(),
                key: key.to_owned(),
            });
        }
        let url = reqwest::Url::parse(text).map_err(|e| format!("location '{text}': {e}"))?;
        match url.scheme() {
            "http" | "https" => Ok(Self::Http(url)),
            other => Err(format!(
                "location '{text}': scheme '{other}' is not supported"
            )),
        }
    }

    /// `location` as given, or relative to this one (same server or bucket).
    pub fn join(&self, location: &str) -> Result<Self, String> {
        if location.contains("://") {
            return Self::parse(location);
        }
        match self {
            Self::Http(url) => url
                .join(location)
                .map(Self::Http)
                .map_err(|e| format!("location '{location}': {e}")),
            Self::S3 { bucket, key } => {
                let dir = key.rsplit_once('/').map_or("", |(dir, _)| dir);
                let key = if dir.is_empty() {
                    location.to_owned()
                } else {
                    format!("{dir}/{location}")
                };
                Ok(Self::S3 {
                    bucket: bucket.clone(),
                    key,
                })
            }
        }
    }

    /// The last path segment, e.g. `latest.json`.
    pub fn file_name(&self) -> &str {
        match self {
            Self::Http(url) => url.path().rsplit('/').next().unwrap_or_default(),
            Self::S3 { key, .. } => key.rsplit('/').next().unwrap_or_default(),
        }
    }
}

/// The answer to a fetch.
pub(crate) enum Fetched {
    /// The bytes and, over HTTP(S), the `ETag` to ask with next time.
    Found(Vec<u8>, Option<String>),
    /// Unchanged since the `ETag` given.
    NotModified,
    /// HTTP 404 or S3 `NoSuchKey`.
    Missing,
}

/// Fetches locations; one HTTP client and (when needed) one S3 client.
/// Every call is timed and its errors counted (`decyra_sdk::ops`).
pub(crate) struct Fetcher {
    http: reqwest::Client,
    s3: Option<aws_sdk_s3::Client>,
    datasource: String,
}

/// A failed call: a short code for the series and the message.
struct Failed {
    code: String,
    message: String,
}

impl Failed {
    fn http(url: &reqwest::Url, error: &reqwest::Error) -> Self {
        let code = if error.is_timeout() {
            "timeout"
        } else if error.is_connect() {
            "connect"
        } else {
            "error"
        };
        Self::new(code, format!("{url}: {error}"))
    }

    fn s3<E, R>(location: &str, error: &SdkError<E, R>) -> Self
    where
        E: ProvideErrorMetadata + std::error::Error + 'static,
        R: std::fmt::Debug,
    {
        let code = match error {
            SdkError::TimeoutError(_) => "timeout".to_owned(),
            SdkError::DispatchFailure(_) => "dispatch".to_owned(),
            other => other.code().unwrap_or("error").to_owned(),
        };
        Self::new(&code, format!("{location}: {}", DisplayErrorContext(error)))
    }

    fn code(&self) -> String {
        self.code.clone()
    }

    fn new(code: &str, message: String) -> Self {
        Self {
            code: code.to_owned(),
            message,
        }
    }
}

impl Fetcher {
    pub async fn new(
        timeout: std::time::Duration,
        s3: Option<(Option<&str>, Option<&str>)>,
        datasource: &str,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| e.to_string())?;
        let s3 = match s3 {
            Some((region, endpoint)) => Some(decyra_aws::s3(region, endpoint).await),
            None => None,
        };
        let datasource = datasource.to_owned();
        Ok(Self {
            http,
            s3,
            datasource,
        })
    }

    /// The bytes at `location`; missing is an error.
    pub async fn bytes(&self, location: &Location) -> Result<Vec<u8>, String> {
        match self.fetch(location, None).await? {
            Fetched::Found(bytes, _) => Ok(bytes),
            _ => Err(format!("{location}: not found")),
        }
    }

    /// Reads `location`; over HTTP(S) only when its `ETag` is not `etag`.
    /// S3 answers a conditional read with an error, so it is read whole
    /// (pointers are small). Missing is an answer, not a failed call.
    pub async fn fetch(&self, location: &Location, etag: Option<&str>) -> Result<Fetched, String> {
        let ds = self.datasource.as_str();
        let result = match location {
            Location::Http(url) => timed(ds, "GET", Failed::code, self.fetch_http(url, etag)).await,
            Location::S3 { bucket, key } => {
                timed(
                    ds,
                    "GetObject",
                    Failed::code,
                    Box::pin(self.fetch_s3(bucket, key)),
                )
                .await
            }
        };
        result.map_err(|e| e.message)
    }

    async fn fetch_http(&self, url: &reqwest::Url, etag: Option<&str>) -> Result<Fetched, Failed> {
        let mut request = self.http.get(url.clone());
        if let Some(etag) = etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        let response = request.send().await.map_err(|e| Failed::http(url, &e))?;
        match response.status() {
            StatusCode::NOT_MODIFIED => return Ok(Fetched::NotModified),
            StatusCode::NOT_FOUND => return Ok(Fetched::Missing),
            status if !status.is_success() => {
                let code = status.as_u16().to_string();
                return Err(Failed::new(&code, format!("{url}: HTTP {status}")));
            }
            _ => {}
        }
        let etag = response.headers().get(ETAG);
        let etag = etag.and_then(|v| v.to_str().ok()).map(str::to_owned);
        let bytes = response.bytes().await.map_err(|e| Failed::http(url, &e))?;
        Ok(Fetched::Found(bytes.to_vec(), etag))
    }

    async fn fetch_s3(&self, bucket: &str, key: &str) -> Result<Fetched, Failed> {
        let location = format!("s3://{bucket}/{key}");
        let unset = || Failed::new("unconfigured", "no S3 client configured".to_owned());
        let s3 = self.s3.as_ref().ok_or_else(unset)?;
        let object = match s3.get_object().bucket(bucket).key(key).send().await {
            Ok(object) => object,
            Err(SdkError::ServiceError(e)) if e.err().is_no_such_key() => {
                return Ok(Fetched::Missing);
            }
            Err(e) => return Err(Failed::s3(&location, &e)),
        };
        let body = object.body.collect().await;
        let body = body.map_err(|e| Failed::new("body", format!("{location}: {e}")))?;
        Ok(Fetched::Found(body.into_bytes().to_vec(), None))
    }

    /// Writes `bytes` (HTTP PUT or S3 `PutObject`).
    pub async fn put(&self, location: &Location, bytes: Vec<u8>) -> Result<(), String> {
        let ds = self.datasource.as_str();
        let result = match location {
            Location::Http(url) => timed(ds, "PUT", Failed::code, self.put_http(url, bytes)).await,
            Location::S3 { bucket, key } => {
                timed(
                    ds,
                    "PutObject",
                    Failed::code,
                    Box::pin(self.put_s3(bucket, key, bytes)),
                )
                .await
            }
        };
        result.map_err(|e| e.message)
    }

    async fn put_http(&self, url: &reqwest::Url, bytes: Vec<u8>) -> Result<(), Failed> {
        let response = self.http.put(url.clone()).body(bytes).send().await;
        let response = response.map_err(|e| Failed::http(url, &e))?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        let code = status.as_u16().to_string();
        Err(Failed::new(&code, format!("{url}: HTTP {status}")))
    }

    async fn put_s3(&self, bucket: &str, key: &str, bytes: Vec<u8>) -> Result<(), Failed> {
        let location = format!("s3://{bucket}/{key}");
        let unset = || Failed::new("unconfigured", "no S3 client configured".to_owned());
        let s3 = self.s3.as_ref().ok_or_else(unset)?;
        let body = aws_sdk_s3::primitives::ByteStream::from(bytes);
        let put = s3.put_object().bucket(bucket).key(key).body(body);
        put.send()
            .await
            .map(|_| ())
            .map_err(|e| Failed::s3(&location, &e))
    }
}

/// `bytes` when they have the pinned digest.
pub(crate) fn verified(bytes: Vec<u8>, pinned: Option<&str>) -> Result<Vec<u8>, String> {
    match pinned {
        Some(pinned) if !pinned.eq_ignore_ascii_case(&decyra_sdk::sha256_hex(&bytes)) => {
            Err("sha256 does not match the pinned digest".into())
        }
        _ => Ok(bytes),
    }
}
