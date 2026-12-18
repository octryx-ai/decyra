//! Model variants, shared by the model blocks (`xgboost`, `onnx`): the
//! packages a glob finds among the bundle's paths, named after their folder
//! below the pattern's fixed part (`models/*/package.json` → `base`,
//! `candidate`); the key a package field gives (`variantBy`: `version` or a
//! dot path below `data`); the package whose version fits a pin (`1.2.0`
//! exactly, `1.2` or `1` as a range, as plugins); and the variant an event
//! picks. So a model import plus a release adds a variant without a change
//! to the flow. Everything but the pick is checked when the revision compiles.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use glob::{MatchOptions, Pattern};
use serde_json::Value;

use crate::{Eval, Template};

/// The bundle paths `pattern` matches, by variant name.
pub fn found(paths: &[&str], pattern: &str) -> Result<BTreeMap<String, String>, String> {
    let glob = Pattern::new(pattern).map_err(|e| format!("packages '{pattern}': {e}"))?;
    let options = MatchOptions {
        require_literal_separator: true,
        ..MatchOptions::new()
    };
    let fixed = fixed_dir(pattern);
    let mut found = BTreeMap::new();
    for path in paths.iter().filter(|p| glob.matches_with(p, options)) {
        let name = name(path, &fixed);
        if found.insert(name.clone(), (*path).to_owned()).is_some() {
            return Err(format!(
                "packages '{pattern}': two packages are named '{name}'"
            ));
        }
    }
    if found.is_empty() {
        return Err(format!(
            "packages '{pattern}' matches no file of the bundle"
        ));
    }
    Ok(found)
}

/// The folders of `pattern` before its first wildcard.
fn fixed_dir(pattern: &str) -> Vec<&str> {
    let parts: Vec<&str> = pattern.split('/').collect();
    let last = parts.len().saturating_sub(1);
    (parts[..last].iter())
        .take_while(|part| !part.contains(['*', '?', '[']))
        .copied()
        .collect()
}

/// The package's folder below the fixed part, or its file stem when it
/// lies in the fixed folder itself.
fn name(path: &str, fixed: &[&str]) -> String {
    let mut parts: Vec<&str> = path.split('/').collect();
    let file = parts.pop().unwrap_or_default();
    let below = parts.get(fixed.len()..).unwrap_or_default();
    if below.is_empty() {
        file.split('.').next().unwrap_or(file).to_owned()
    } else {
        below.join("/")
    }
}

/// `path` relative to the directory of `file` (`.` and `..` resolved), as
/// a package names its model files; `None` when it climbs above the bundle root.
pub fn beside(file: &str, path: &str) -> Option<String> {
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

/// A variant as `variantBy` and `version` see it: its name and, for a
/// package, the package's `version` and `data`.
pub type Described<'a> = (&'a str, Option<(&'a str, &'a Value)>);

/// Variant names by the value of a package field (`variantBy`); every
/// variant must be a package with a text or number there, each its own.
pub fn keys<'a>(
    field: &str,
    variants: impl IntoIterator<Item = Described<'a>>,
) -> Result<HashMap<String, String>, String> {
    let mut keys: HashMap<String, String> = HashMap::new();
    for (name, package) in variants {
        let (version, data) =
            package.ok_or_else(|| format!("variantBy: variant '{name}' is no package"))?;
        let key = key_of(field, version, data)?
            .ok_or_else(|| format!("variantBy: package of '{name}' has no text at {field}"))?;
        if let Some(other) = keys.insert(key.clone(), name.to_owned()) {
            return Err(format!(
                "variantBy: '{other}' and '{name}' both have {field} '{key}'"
            ));
        }
    }
    Ok(keys)
}

/// The text at `version`, or at a dot path below `data` (numbers as text).
fn key_of(field: &str, version: &str, data: &Value) -> Result<Option<String>, String> {
    if field == "version" {
        return Ok(Some(version.to_owned()));
    }
    let path = field
        .strip_prefix("data.")
        .ok_or_else(|| format!("variantBy '{field}': give version or data.<path>"))?;
    Ok(
        match path.split('.').try_fold(data, |v, part| v.get(part)) {
            Some(Value::String(text)) => Some(text.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        },
    )
}

/// The name of the package with the highest version that fits `want`
/// (dot parts compared as numbers where both are numbers, else as text).
pub fn newest<'a>(
    want: &str,
    variants: impl IntoIterator<Item = Described<'a>>,
) -> Result<String, String> {
    let mut fitting: Vec<(&str, &str)> = (variants.into_iter())
        .filter_map(|(name, package)| package.map(|(version, _)| (name, version)))
        .filter(|(_, version)| decyra_model::steps::version_fits(want, version))
        .collect();
    fitting.sort_by(|a, b| compare(a.1, b.1));
    match fitting[..] {
        [] => Err(format!("version '{want}' fits no package")),
        [.., (other, a), (name, b)] if a == b => Err(format!(
            "version '{want}': '{other}' and '{name}' both have version {b}"
        )),
        [.., (name, _)] => Ok(name.to_owned()),
    }
}

fn compare(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| v.split('.').map(str::to_owned).collect::<Vec<_>>();
    let (a, b) = (parts(a), parts(b));
    for (x, y) in a.iter().zip(&b) {
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// Which variant an event asks for: a template giving its name, or with
/// `variantBy` the field's value; `null` asks for the model given directly.
pub struct Pick {
    variant: Option<Template>,
    keys: Option<(String, HashMap<String, String>)>,
}

impl Pick {
    pub fn new(variant: Option<Template>, keys: Option<(String, HashMap<String, String>)>) -> Self {
        Self { variant, keys }
    }

    /// The event's variant (its name) or, without one, `direct`.
    pub fn choose<'m, T>(
        &self,
        ev: &mut Eval<'_>,
        variants: &'m BTreeMap<String, T>,
        direct: Option<&'m T>,
    ) -> Result<(Option<&'m str>, &'m T), String> {
        let name = match &self.variant {
            Some(template) => match ev.template(template)? {
                Value::String(name) => Some(name),
                Value::Null => None,
                other => return Err(format!("variant must be text, got {other}")),
            },
            None => None,
        };
        let name = match (name, &self.keys) {
            (Some(key), Some((field, keys))) => Some(
                keys.get(&key)
                    .cloned()
                    .ok_or_else(|| format!("no model variant has {field} '{key}'"))?,
            ),
            (name, _) => name,
        };
        match name {
            Some(name) => (variants.get_key_value(&name))
                .map(|(name, variant)| (Some(name.as_str()), variant))
                .ok_or_else(|| format!("unknown model variant '{name}'")),
            None => direct
                .map(|d| (None, d))
                .ok_or_else(|| "no model variant picked".into()),
        }
    }
}
