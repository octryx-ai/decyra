//! Variants found in the bundle instead of listed: `packages` is a glob over
//! bundle paths (e.g. `models/*/package.json`) and every package it matches
//! is a variant, named after its folder below the pattern's fixed part
//! (`base`, `candidate`). `variantBy` names a package field (`version` or a
//! dot path below `data`, e.g. `data.bundle_sha256`) whose value picks the
//! variant at runtime instead of its name. The mechanism is shared with
//! `onnx` (`decyra_sdk::variants`); this file maps it onto model sets.

use std::collections::{BTreeMap, HashMap};

use decyra_sdk::variants;

use crate::ensemble::{Ensemble, SetConfig};

/// The packages `pattern` matches by variant name, as model sets.
pub(crate) fn packages(
    paths: &[&str],
    pattern: &str,
) -> Result<BTreeMap<String, SetConfig>, String> {
    Ok((variants::found(paths, pattern)?.into_iter())
        .map(|(name, path)| (name, SetConfig::package(path)))
        .collect())
}

/// Variant names by the value of a package field (`variantBy`).
pub(crate) fn keys(
    field: &str,
    sets: &BTreeMap<String, Ensemble>,
) -> Result<HashMap<String, String>, String> {
    variants::keys(
        field,
        (sets.iter()).map(|(name, ensemble)| {
            let package = ensemble.package.as_ref();
            (
                name.as_str(),
                package.map(|p| (p.version.as_str(), &p.data)),
            )
        }),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn variants_are_named_after_their_place_below_the_fixed_part() {
        let paths = [
            "m/a/package.json",
            "m/b/c/package.json",
            "m/x.json",
            "n/a/package.json",
        ];
        let names = |pattern| -> Vec<String> {
            super::packages(&paths, pattern)
                .unwrap()
                .into_keys()
                .collect()
        };
        assert_eq!(names("m/*/package.json"), ["a"]);
        assert_eq!(names("m/**/package.json"), ["a", "b/c"]);
        assert_eq!(names("m/*.json"), ["x"]);
        assert_eq!(names("*/a/package.json"), ["m/a", "n/a"]);
    }

    #[test]
    fn a_version_pin_takes_the_highest_fitting_package() {
        let data = serde_json::Value::Null;
        let all = [("a", "1.2.0"), ("b", "1.10.0"), ("c", "2.0.0"), ("d", "x")];
        let newest = |want| {
            decyra_sdk::variants::newest(want, all.iter().map(|(n, v)| (*n, Some((*v, &data)))))
        };
        assert_eq!(newest("1").unwrap(), "b");
        assert_eq!(newest("1.2").unwrap(), "a");
        assert_eq!(newest("2.0.0").unwrap(), "c");
        assert_eq!(newest("x").unwrap(), "d");
        assert!(newest("3").unwrap_err().contains("fits no package"));
    }
}
