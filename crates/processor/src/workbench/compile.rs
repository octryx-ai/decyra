//! `POST /compile`: what a release of the draft delivers. The authoring
//! system freezes it with the reviewed source (`docs/delivery-contract.md`
//! §1.5), so a server runs exactly the bundle this workbench checked: for a
//! draft in the project form the files of its compiled bundle, else only
//! the draft's digest (the draft is the bundle). Only a clean draft has an
//! artifact; problems answer 422 like `/check`.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use base64::Engine as _;
use serde_json::{Map, Value, json};

use super::draft::Draft;
use super::{Bench, Problems, with_draft};

pub(super) async fn compile(
    State(bench): State<Arc<Bench>>,
    headers: HeaderMap,
    Json(draft): Json<Draft>,
) -> Response {
    let rt = bench.rt.clone();
    with_draft(&bench, &headers, &draft, |loaded| async move {
        let problems = loaded.check(&rt).await?;
        if !problems.is_empty() {
            return Err(anyhow::Error::new(Problems(problems)));
        }
        let (dir, project) = (loaded.dir().to_owned(), loaded.project_form());
        tokio::task::spawn_blocking(move || artifact(&dir, project)).await?
    })
    .await
}

/// `{projectForm, digest, files?, binaries?}`: the digest as a server
/// computes it after unpacking (`decyra_model::digest_dir`).
fn artifact(dir: &Path, project: bool) -> Result<Value> {
    let digest = decyra_model::digest_dir(dir)?;
    if !project {
        return Ok(json!({"projectForm": false, "digest": digest}));
    }
    let (mut files, mut binaries) = (Map::new(), Map::new());
    collect(dir, "", &mut files, &mut binaries)?;
    Ok(json!({"projectForm": true, "digest": digest, "files": files, "binaries": binaries}))
}

/// Every file under `dir` by relative path: UTF-8 text without NUL as is,
/// anything else in base64. Hidden entries do not count (as in the digest).
fn collect(
    dir: &Path,
    prefix: &str,
    files: &mut Map<String, Value>,
    binaries: &mut Map<String, Value>,
) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = format!("{prefix}{name}");
        if entry.file_type()?.is_dir() {
            collect(&entry.path(), &format!("{path}/"), files, binaries)?;
            continue;
        }
        let bytes = std::fs::read(entry.path())?;
        match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => {
                files.insert(path, Value::String(text));
            }
            Ok(text) => {
                binaries.insert(path, base64(text.as_bytes()));
            }
            Err(error) => {
                binaries.insert(path, base64(error.as_bytes()));
            }
        }
    }
    Ok(())
}

fn base64(bytes: &[u8]) -> Value {
    Value::String(base64::engine::general_purpose::STANDARD.encode(bytes))
}
