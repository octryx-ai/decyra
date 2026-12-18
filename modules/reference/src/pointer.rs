//! The pointer document and publishing behind it. A pointer names the
//! current main document and, optionally, artifacts by name (e.g. a
//! database next to a JSON document), each with location and SHA-256:
//! `{"location": "rates-7.json", "sha256": "…", "artifacts": {"geo":
//! {"location": "geo-7.mmdb", "sha256": "…"}}}`. Locations are relative to
//! the pointer or absolute; unknown keys are ignored, so older readers
//! still find the main document.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tracing::warn;

use crate::data::Pointed;
use crate::fetch::Fetched;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct PointerDoc {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    artifacts: BTreeMap<String, Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub location: String,
    pub sha256: String,
}

impl PointerDoc {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| format!("pointer: {e}"))
    }

    /// The main document, or the artifact `name`.
    pub fn entry(self, artifact: Option<&str>) -> Result<Entry, String> {
        match (artifact, self.location, self.sha256) {
            (Some(name), ..) => self
                .artifacts
                .get(name)
                .cloned()
                .ok_or_else(|| format!("pointer names no artifact '{name}'")),
            (None, Some(location), Some(sha256)) => Ok(Entry { location, sha256 }),
            (None, ..) => Err("pointer names no main document".into()),
        }
    }
}

/// A file to publish under a plain name next to the pointer.
pub(crate) struct Upload {
    pub name: String,
    pub bytes: Vec<u8>,
}

impl Pointed {
    /// Writes the files, then the pointer naming them; entries not given
    /// stay as the previous pointer had them. Readers switch only after the
    /// pointer changed, so they never see a pointer to an incomplete file.
    pub async fn publish(
        &self,
        main: Option<Upload>,
        artifacts: Vec<(String, Upload)>,
    ) -> Result<Value, String> {
        let mut doc = self.previous().await?;
        let mut out = Map::new();
        let mut written = Map::new();
        for (key, upload) in artifacts {
            let (entry, shown) = self.write(upload).await?;
            written.insert(key.clone(), shown);
            doc.artifacts.insert(key, entry);
        }
        if let Some(upload) = main {
            let (entry, shown) = self.write(upload).await?;
            doc.location = Some(entry.location);
            doc.sha256 = Some(entry.sha256);
            out = shown.as_object().cloned().unwrap_or_default();
        }
        let pointer = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
        self.fetcher.put(&self.pointer, pointer).await?;
        if !written.is_empty() {
            out.insert("artifacts".into(), Value::Object(written));
        }
        Ok(Value::Object(out))
    }

    /// The pointer as it is now; empty when there is none or it is not
    /// readable as one (it is replaced).
    async fn previous(&self) -> Result<PointerDoc, String> {
        match self.fetcher.fetch(&self.pointer, None).await? {
            Fetched::Found(bytes, _) => Ok(PointerDoc::parse(&bytes).unwrap_or_else(|error| {
                warn!(%error, "previous pointer replaced");
                PointerDoc::default()
            })),
            _ => Ok(PointerDoc::default()),
        }
    }

    /// Writes one file; its entry and `{name, sha256, location}`.
    async fn write(&self, upload: Upload) -> Result<(Entry, Value), String> {
        let Upload { name, bytes } = upload;
        let plain = !name.is_empty() && !name.contains('/') && name != "." && name != "..";
        if !plain || name == self.pointer.file_name() {
            return Err(format!("name '{name}' must be a plain file name"));
        }
        let sha256 = decyra_sdk::sha256_hex(&bytes);
        let location = self.pointer.join(&name)?;
        self.fetcher.put(&location, bytes).await?;
        let shown = json!({"name": name, "sha256": sha256, "location": location.to_string()});
        Ok((
            Entry {
                location: name,
                sha256,
            },
            shown,
        ))
    }
}
