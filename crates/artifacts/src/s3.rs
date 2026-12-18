//! The S3 backend on the AWS SDK: credentials from the default chain (IRSA
//! in the cluster), region and endpoint from the installation.

use std::path::Path;

use aws_sdk_s3::error::DisplayErrorContext;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::operation::head_object::HeadObjectError;
use aws_sdk_s3::primitives::ByteStream;

use crate::store::{Fetch, Sink, StoreSettings};

pub struct Bucket {
    client: aws_sdk_s3::Client,
    name: String,
    prefix: String,
}

impl Bucket {
    pub async fn open(bucket: &str, prefix: &str, settings: &StoreSettings) -> Self {
        let client = decyra_aws::s3(settings.region.as_deref(), settings.endpoint.as_deref()).await;
        Self {
            client,
            name: bucket.to_owned(),
            prefix: prefix.trim_matches('/').to_owned(),
        }
    }

    fn key(&self, sha256: &str) -> String {
        if self.prefix.is_empty() {
            format!("sha256/{sha256}")
        } else {
            format!("{}/sha256/{sha256}", self.prefix)
        }
    }

    fn at(&self, sha256: &str) -> String {
        format!("s3://{}/{}", self.name, self.key(sha256))
    }

    pub(crate) async fn read(&self, sha256: &str, sink: &mut Sink) -> Result<(), Fetch> {
        let request = self.client.get_object().bucket(&self.name);
        let object = match request.key(self.key(sha256)).send().await {
            Ok(object) => object,
            Err(e)
                if e.as_service_error()
                    .is_some_and(GetObjectError::is_no_such_key) =>
            {
                return Err(Fetch::Missing);
            }
            Err(e) => {
                let why = format!("{}: {}", self.at(sha256), DisplayErrorContext(&e));
                return Err(Fetch::Failed(why));
            }
        };
        let mut body = object.body;
        loop {
            let chunk = body.try_next().await;
            match chunk.map_err(|e| Fetch::Failed(format!("{}: {e}", self.at(sha256))))? {
                Some(chunk) => sink.push(&chunk).await?,
                None => return Ok(()),
            }
        }
    }

    pub async fn contains(&self, sha256: &str) -> Result<bool, String> {
        let request = self.client.head_object().bucket(&self.name);
        match request.key(self.key(sha256)).send().await {
            Ok(_) => Ok(true),
            Err(e)
                if e.as_service_error()
                    .is_some_and(HeadObjectError::is_not_found) =>
            {
                Ok(false)
            }
            // Without s3:ListBucket, S3 answers a missing object with 403, not
            // 404. Taken as missing: the upload is content-addressed, so a
            // second one changes nothing, and without the right to write it
            // fails with its own error.
            Err(e) if e.raw_response().is_some_and(|r| r.status().as_u16() == 403) => Ok(false),
            Err(e) => Err(format!("{}: {}", self.at(sha256), DisplayErrorContext(&e))),
        }
    }

    pub async fn put(&self, sha256: &str, from: &Path) -> Result<(), String> {
        let body = ByteStream::from_path(from)
            .await
            .map_err(|e| format!("{}: {e}", from.display()))?;
        let request = self.client.put_object().bucket(&self.name);
        request
            .key(self.key(sha256))
            .body(body)
            .send()
            .await
            .map(|_| ())
            .map_err(|e| format!("{}: {}", self.at(sha256), DisplayErrorContext(&e)))
    }
}
