//! `renameAll: {match, to, substring, case}` of a `map`: every field whose
//! name matches the pattern gets a new name (as RS `RenameAll` does). The
//! whole name must match unless `substring` is set, then every match in the
//! name is replaced; `$1`, `${name}` in `to` insert groups; `case: upper` or
//! `lower` changes the new name. Values stay. When two fields get one name,
//! the one whose old name sorts later wins (maps are ordered by key).

use decyra_sdk::pattern::Pattern;
use rhai::Dynamic;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Case {
    Upper,
    Lower,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RenameAllConfig {
    /// The pattern a field name must match (the whole name, unless `substring`).
    #[serde(rename = "match")]
    pattern: String,
    /// The new name; `$1`, `${name}` insert groups.
    to: String,
    /// Replace every match in the name instead of matching the whole name.
    #[serde(default)]
    substring: bool,
    #[serde(default)]
    case: Option<Case>,
}

pub(crate) struct RenameAll {
    pattern: Pattern,
    to: String,
    case: Option<Case>,
}

impl RenameAll {
    pub(crate) fn compile(config: &RenameAllConfig) -> Result<Self, String> {
        let written = if config.substring {
            config.pattern.clone()
        } else {
            format!("^(?:{})$", config.pattern)
        };
        let pattern =
            Pattern::new(&written).map_err(|e| format!("renameAll: invalid pattern: {e}"))?;
        Ok(Self {
            pattern,
            to: config.to.clone(),
            case: config.case,
        })
    }

    /// Renames the matching fields of `map` in place.
    pub(crate) fn apply(&self, map: &mut rhai::Map) -> Result<(), String> {
        let mut moved: Vec<(String, Dynamic)> = Vec::new();
        let names: Vec<String> = map.keys().map(ToString::to_string).collect();
        for name in names {
            if !self
                .pattern
                .is_match(&name)
                .map_err(|e| format!("renameAll: {e}"))?
            {
                continue;
            }
            let new = self
                .pattern
                .replace_all(&name, &self.to)
                .map_err(|e| format!("renameAll: {e}"))?;
            let new = match self.case {
                Some(Case::Upper) => new.to_uppercase(),
                Some(Case::Lower) => new.to_lowercase(),
                None => new,
            };
            if new != name
                && let Some(value) = map.remove(name.as_str())
            {
                moved.push((new, value));
            }
        }
        for (name, value) in moved {
            map.insert(name.into(), value);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rhai::Dynamic;

    use super::{RenameAll, RenameAllConfig};

    fn run(config: serde_json::Value, fields: &[(&str, i64)]) -> Vec<(String, i64)> {
        let config: RenameAllConfig = serde_json::from_value(config).unwrap();
        let mut map: rhai::Map = fields
            .iter()
            .map(|(k, v)| ((*k).into(), Dynamic::from(*v)))
            .collect();
        RenameAll::compile(&config)
            .unwrap()
            .apply(&mut map)
            .unwrap();
        map.into_iter()
            .map(|(k, v)| (k.to_string(), v.as_int().unwrap()))
            .collect()
    }

    #[test]
    fn whole_names_substrings_case_and_collisions() {
        let whole = run(
            serde_json::json!({"match": "IDVAR_(.*)", "to": "$1", "case": "lower"}),
            &[("IDVAR_CARD", 1), ("X_IDVAR_Y", 2)],
        );
        assert_eq!(whole, [("X_IDVAR_Y".into(), 2), ("card".into(), 1)]);
        let substring = run(
            serde_json::json!({"match": "_", "to": ".", "substring": true}),
            &[("a_b_c", 1), ("d", 2)],
        );
        assert_eq!(substring, [("a.b.c".into(), 1), ("d".into(), 2)]);
        let collision = run(
            serde_json::json!({"match": "(a|b)", "to": "x"}),
            &[("a", 1), ("b", 2)],
        );
        assert_eq!(
            collision,
            [("x".into(), 2)],
            "the name that sorts later wins"
        );
    }
}
