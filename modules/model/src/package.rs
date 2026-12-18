//! A model package: one released model version as a single artifact, its
//! boosters together with the values that belong to them (e.g. probability
//! cuts, calibration) and its version. A JSON file in the bundle:
//! `{version, models: [{model, rounds, sha256}], data}`. Model paths are
//! relative to the package file and every model carries its SHA-256, so the
//! package's own SHA-256 (`sha256` next to `package`) pins all of it.

use decyra_sdk::{CompileCx, sha256_hex};
use serde::Deserialize;
use serde_json::Value;

use crate::ensemble::Member;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: String,
    models: Vec<Member>,
    /// Values scripts need with exactly this model (cuts, calibration).
    #[serde(default)]
    data: Value,
    /// Input names in model order, when the boosters have none.
    features: Option<Vec<String>>,
}

/// What a package adds to its boosters.
pub(crate) struct Package {
    pub version: String,
    pub data: Value,
    pub features: Option<Vec<String>>,
}

/// The package's members (paths resolved within the bundle) and the rest.
pub(crate) fn load(
    cx: &CompileCx<'_>,
    file: &str,
    sha256: Option<&str>,
) -> Result<(Vec<Member>, Package), String> {
    let (text, _) = pinned(cx, file, sha256)?;
    // YAML or JSON by the extension, like every data file of the bundle.
    let manifest: Manifest = decyra_sdk::data_file::parse(file, text)
        .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        .map_err(|e| format!("package '{file}': {e}"))?;
    if manifest.models.is_empty() {
        return Err(format!("package '{file}': models is empty"));
    }
    let mut members = manifest.models;
    for member in &mut members {
        if member.sha256.is_none() {
            return Err(format!(
                "package '{file}': model '{}' needs its sha256",
                member.model
            ));
        }
        member.model = decyra_sdk::variants::beside(file, &member.model)
            .ok_or_else(|| format!("package '{file}': '{}' leaves the bundle", member.model))?;
    }
    let package = Package {
        version: manifest.version,
        data: manifest.data,
        features: manifest.features,
    };
    Ok((members, package))
}

/// A bundle file's text and SHA-256, checked against the pinned one.
pub(crate) fn pinned<'a>(
    cx: &CompileCx<'a>,
    file: &str,
    sha256: Option<&str>,
) -> Result<(&'a str, String), String> {
    let (bytes, actual) = pinned_bytes(cx, file, sha256)?;
    let text = std::str::from_utf8(bytes).map_err(|_| format!("'{file}' is not text"))?;
    Ok((text, actual))
}

/// A bundle file's content (as nodes read it: unpacked) and SHA-256,
/// checked against the pinned one.
pub(crate) fn pinned_bytes<'a>(
    cx: &CompileCx<'a>,
    file: &str,
    sha256: Option<&str>,
) -> Result<(&'a [u8], String), String> {
    let bytes = cx.file_bytes(file)?;
    let actual = sha256_hex(bytes);
    match sha256 {
        Some(pinned) if !actual.eq_ignore_ascii_case(pinned) => {
            Err(format!("'{file}': sha256 {actual} is not the pinned one"))
        }
        _ => Ok((bytes, actual)),
    }
}
