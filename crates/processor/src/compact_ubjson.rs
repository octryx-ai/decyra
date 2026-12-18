//! `decyra bundle compact --ubjson`: the JSON boosters of model packages
//! (`{version, models: [{model, sha256}]}`) saved as `XGBoost` UBJSON. Each
//! member gets its new path and SHA-256, each changed package is written
//! again, and where YAML pins a package's SHA-256 the old value is replaced
//! by the new one. A booster that YAML names directly, or that does not
//! read as a booster, stays JSON.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use decyra_module_model::{Booster, ubjson};
use decyra_sdk::sha256_hex;
use serde_json::Value;

/// A converted booster: its new bundle path and SHA-256.
type Converted = BTreeMap<String, (String, String)>;

pub fn convert(root: &Path) -> Result<()> {
    let files = decyra_model::file_sizes(root)?;
    let yaml: Vec<String> = files
        .iter()
        .map(|(p, _)| p.clone())
        .filter(|p| crate::compact::has_extension(p, &["yaml", "yml"]))
        .collect();
    let yaml_text: String = yaml
        .iter()
        .filter_map(|p| std::fs::read_to_string(root.join(p)).ok())
        .collect();
    let mut converted = Converted::new();
    let mut pins = Vec::new();
    for (path, _) in &files {
        let Some(mut package) = package(root, path) else {
            continue;
        };
        let old = sha256_hex(&std::fs::read(root.join(path))?);
        if members(root, path, &mut package, &yaml_text, &mut converted)? {
            let text = serde_json::to_string_pretty(&package)? + "\n";
            std::fs::write(root.join(path), &text).with_context(|| path.clone())?;
            pins.push((old, sha256_hex(text.as_bytes())));
            println!("package  {path}");
        }
    }
    for (old, (new, _)) in &converted {
        std::fs::remove_file(root.join(old)).with_context(|| old.clone())?;
        println!("ubjson   {old} → {new}");
    }
    repin(root, &yaml, &pins)
}

/// Replaces old package SHA-256 values with the new ones in YAML, as text.
fn repin(root: &Path, yaml: &[String], pins: &[(String, String)]) -> Result<()> {
    for file in yaml {
        let text = std::fs::read_to_string(root.join(file))?;
        let pinned = pins
            .iter()
            .fold(text.clone(), |t, (old, new)| t.replace(old, new));
        if pinned != text {
            std::fs::write(root.join(file), pinned)?;
            println!("pin      {file}: package SHA-256 updated");
        }
    }
    Ok(())
}

/// A JSON file shaped like a model package.
fn package(root: &Path, path: &str) -> Option<Value> {
    if !crate::compact::has_extension(path, &["json"]) {
        return None;
    }
    let value: Value = serde_json::from_slice(&std::fs::read(root.join(path)).ok()?).ok()?;
    (value["version"].is_string() && value["models"].is_array()).then_some(value)
}

/// Converts the package's JSON members; whether the package changed.
fn members(
    root: &Path,
    package: &str,
    manifest: &mut Value,
    yaml: &str,
    converted: &mut Converted,
) -> Result<bool> {
    let mut changed = false;
    for member in manifest["models"].as_array_mut().into_iter().flatten() {
        let Some(model) = member["model"].as_str().map(str::to_owned) else {
            continue;
        };
        let Some(path) = beside(package, &model).filter(|p| p.strip_suffix(".json").is_some())
        else {
            continue;
        };
        let name = path.rsplit('/').next().unwrap_or(&path);
        if yaml.contains(name) || (!root.join(&path).is_file() && !converted.contains_key(&path)) {
            continue;
        }
        if !converted.contains_key(&path) {
            let Some(done) = booster(root, &path)? else {
                continue;
            };
            converted.insert(path.clone(), done);
        }
        let (_, sha256) = &converted[&path];
        member["model"] = Value::String(format!("{}.ubj", model.trim_end_matches(".json")));
        member["sha256"] = Value::String(sha256.clone());
        changed = true;
    }
    Ok(changed)
}

/// Writes `<name>.ubj` beside a JSON booster; `None` when it is no booster.
fn booster(root: &Path, path: &str) -> Result<Option<(String, String)>> {
    let document: Value = match serde_json::from_slice(&std::fs::read(root.join(path))?) {
        Ok(document) => document,
        Err(_) => return Ok(None),
    };
    if Booster::parse(&document).is_err() {
        return Ok(None);
    }
    let bytes = ubjson::write(&document);
    let new = format!("{}.ubj", path.trim_end_matches(".json"));
    std::fs::write(root.join(&new), &bytes).with_context(|| new.clone())?;
    Ok(Some((new, sha256_hex(&bytes))))
}

/// `path` relative to the folder of `file`; `None` above the bundle root.
fn beside(file: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = file.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}
