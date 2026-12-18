//! Named secrets in datasource and entrypoint configs: `${secret:name}`
//! anywhere in a string value. A name resolves to the file
//! `<secrets dir>/<name>` (`DECYRA_SECRETS_DIR`, e.g. a mounted Kubernetes
//! secret), else to the variable `DECYRA_SECRET_<NAME>` (upper case, `-` and
//! `.` as `_`). Nothing else of the pod is reachable, so a bundle cannot read
//! arbitrary files or variables. Errors name the secret, never its value.
//!
//! `${setting:name}` is the same for values that are not secret (a table or
//! bucket name per environment): the file `<settings dir>/<name>`
//! (`DECYRA_SETTINGS_DIR`, e.g. a mounted config map), else the variable
//! `DECYRA_SETTING_<NAME>`.

use std::path::PathBuf;

use serde_json::{Map, Value};

const OPEN: &str = "${secret:";
const SETTING: &str = "${setting:";

#[derive(Debug, Clone, Default)]
pub struct Secrets {
    pub dir: Option<PathBuf>,
    pub settings_dir: Option<PathBuf>,
    /// Where pointer files of a bundle are read from (the artifact cache).
    pub artifacts: Option<std::sync::Arc<decyra_artifacts::Artifacts>>,
}

impl Secrets {
    /// Datasource and entrypoint configs: secrets and settings.
    pub fn resolve(&self, config: &Map<String, Value>) -> Result<Map<String, Value>, String> {
        self.walk(config, &[OPEN, SETTING])
    }

    /// The bundle at `dir` with `${setting:name}` also resolved in node
    /// configs (pipelines and composite blocks). Secrets stay out of nodes:
    /// node configs show up in traces, simulations and the catalog.
    pub fn load(&self, dir: &std::path::Path) -> anyhow::Result<decyra_model::Bundle> {
        let mut bundle = decyra_model::load_dir_with(dir, self.resolver())?;
        self.settle(&mut bundle)?;
        Ok(bundle)
    }

    /// Pointer files resolve from the artifact cache; without one they are
    /// load problems.
    pub fn resolver(&self) -> &dyn decyra_model::Resolve {
        match &self.artifacts {
            Some(artifacts) => artifacts.as_ref(),
            None => &decyra_model::pointer::NoStore,
        }
    }

    pub fn settle(&self, bundle: &mut decyra_model::Bundle) -> anyhow::Result<()> {
        use decyra_model::block::Implementation;
        let in_blocks =
            bundle
                .blocks
                .values_mut()
                .filter_map(|b| match &mut b.spec.implementation {
                    Implementation::Composite { nodes, .. } => Some(nodes),
                    _ => None,
                });
        let in_pipelines = bundle.pipelines.values_mut().map(|p| &mut p.spec.nodes);
        for node in in_blocks.chain(in_pipelines).flatten() {
            node.config = (self.walk(&node.config, &[SETTING]))
                .map_err(|e| anyhow::anyhow!("node '{}': {e}", node.id))?;
        }
        // Secrets a plugin may hand to HTTP stay in its grants, out of nodes.
        for plugin in bundle.plugins.values_mut() {
            for (name, value) in &mut plugin.spec.grants.secrets {
                *value = self.substitute(value, &[OPEN, SETTING]).map_err(|e| {
                    anyhow::anyhow!("plugin '{}', secret '{name}': {e}", plugin.name)
                })?;
            }
        }
        // Steps are checked from their arguments: settle those as well.
        let steps = bundle
            .pipelines
            .values_mut()
            .flat_map(|p| &mut p.spec.steps);
        for step in steps {
            step.args = (self.walk(&step.args, &[SETTING]))
                .map_err(|e| anyhow::anyhow!("step '{}': {e}", step.value_name()))?;
        }
        Ok(())
    }

    fn walk(
        &self,
        config: &Map<String, Value>,
        opens: &[&str],
    ) -> Result<Map<String, Value>, String> {
        config
            .iter()
            .map(|(k, v)| Ok((k.clone(), self.value(v, opens)?)))
            .collect()
    }

    fn value(&self, v: &Value, opens: &[&str]) -> Result<Value, String> {
        Ok(match v {
            Value::String(text) if opens.iter().any(|o| text.contains(o)) => {
                Value::String(self.substitute(text, opens)?)
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|i| self.value(i, opens))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Value::Object(self.walk(map, opens)?),
            other => other.clone(),
        })
    }

    /// One text with its secrets and settings, e.g. a key of `encryption`.
    pub fn secret_text(&self, text: &str) -> Result<String, String> {
        self.substitute(text, &[OPEN, SETTING])
    }

    fn substitute(&self, text: &str, opens: &[&str]) -> Result<String, String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        loop {
            let next = (opens.iter().copied())
                .filter_map(|open| Some((rest.find(open)?, open)))
                .min();
            let Some((start, open)) = next else { break };
            out.push_str(&rest[..start]);
            let after = &rest[start + open.len()..];
            let end = after.find('}').ok_or_else(|| format!("unclosed {open}"))?;
            let name = &after[..end];
            let value = if open == OPEN {
                self.lookup(name)?
            } else {
                self.setting(name)?
            };
            out.push_str(&value);
            rest = &after[end + 1..];
        }
        out.push_str(rest);
        Ok(out)
    }

    fn lookup(&self, name: &str) -> Result<String, String> {
        if !valid(name) {
            return Err(format!("invalid secret name '{name}'"));
        }
        let variable = format!("DECYRA_SECRET_{}", upper(name));
        named(self.dir.as_ref(), name, &variable)
            .ok_or_else(|| format!("secret '{name}' not found"))?
            .map_err(|()| format!("secret '{name}' is not readable"))
    }

    fn setting(&self, name: &str) -> Result<String, String> {
        if !valid(name) {
            return Err(format!("invalid setting name '{name}'"));
        }
        let variable = format!("DECYRA_SETTING_{}", upper(name));
        named(self.settings_dir.as_ref(), name, &variable)
            .ok_or_else(|| format!("setting '{name}' not found (file or {variable})"))?
            .map_err(|()| format!("setting '{name}' is not readable"))
    }
}

/// The file `<dir>/<name>` without trailing line ends, else `variable`.
fn named(dir: Option<&PathBuf>, name: &str, variable: &str) -> Option<Result<String, ()>> {
    if let Some(path) = dir.map(|d| d.join(name)).filter(|p| p.is_file()) {
        let text = std::fs::read_to_string(&path).map_err(|_| ());
        return Some(text.map(|t| t.trim_end_matches(['\n', '\r']).to_owned()));
    }
    std::env::var(variable).ok().map(Ok)
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

fn upper(name: &str) -> String {
    name.to_ascii_uppercase().replace(['-', '.'], "_")
}

#[cfg(test)]
mod tests {
    use super::Secrets;
    use serde_json::json;

    #[test]
    fn settings_and_secrets_resolve_side_by_side() {
        let root = std::env::temp_dir().join(format!("decyra-settings-{}", std::process::id()));
        let (secrets, settings) = (root.join("secrets"), root.join("settings"));
        std::fs::create_dir_all(&secrets).unwrap();
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(secrets.join("unit.password"), "pw\n").unwrap();
        std::fs::write(settings.join("job-table"), "k3-locks\n").unwrap();
        let named = Secrets {
            dir: Some(secrets),
            settings_dir: Some(settings),
            artifacts: None,
        };
        let config = json!({"table": "${setting:job-table}", "url": "u:${secret:unit.password}@${setting:job-table}"});
        let resolved = named.resolve(config.as_object().unwrap()).unwrap();
        assert_eq!(resolved["table"], "k3-locks");
        assert_eq!(resolved["url"], "u:pw@k3-locks");
        let missing = json!({"x": "${setting:nowhere}"});
        let error = named.resolve(missing.as_object().unwrap()).unwrap_err();
        assert!(error.contains("DECYRA_SETTING_NOWHERE"), "{error}");
        let bad = json!({"x": "${setting:../etc}"});
        assert!(named.resolve(bad.as_object().unwrap()).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
