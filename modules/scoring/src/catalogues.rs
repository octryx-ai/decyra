//! `types: {use: <catalogue>}` in a model: the bundle's type catalogues
//! (`decyra-compiled/type-catalogs/<name>.json`, written once per bundle
//! when the solution compiles) in place of `use`; the model's own
//! declarations win. Their checksum goes into the key the parsed model is
//! kept under, so a changed catalogue is never served from an old plan. A
//! model without `types` takes the catalogues its block names
//! (`typeCatalogs`, the binding set's types written at compile time).

use std::collections::{BTreeMap, BTreeSet};

use decyra_sdk::CompileCx;
use serde_json::{Map, Value};

use crate::tables::{Fallible, Tables};

pub(crate) struct Catalogues {
    entries: BTreeMap<String, Map<String, Value>>,
    /// The block's `typeCatalogs` setting (for models without `types`).
    block: Map<String, Value>,
    /// The checksum of the catalogues used, empty when none.
    pub key: String,
}

impl Catalogues {
    /// The catalogues the step's models (every variant) use.
    pub fn of(
        tables: &Tables<'_, '_>,
        kind: &str,
        model: &Value,
        block: &[String],
        cx: &CompileCx<'_>,
    ) -> Fallible<Self> {
        let mut settings = Map::new();
        if !block.is_empty() {
            settings.insert("typeCatalogs".into(), serde_json::json!(block));
        }
        let with = |m: &Value| decyra_models::catalogue::with_block_catalogues(m, &settings);
        let used = tables.each(&format!("{kind} catalogues"), model, |m| Ok(uses(&with(m))))?;
        let names: BTreeSet<&String> = used.iter().flat_map(|u| u.iter()).collect();
        let (mut entries, mut all) = (BTreeMap::new(), String::new());
        for name in names {
            let path = format!("decyra-compiled/type-catalogs/{name}.json");
            let text = cx.file(&path).map_err(|_| {
                format!("types: no type catalogue '{name}' in the bundle (type_catalogs:)")
            })?;
            all.push_str(text);
            let parsed: Map<String, Value> =
                serde_json::from_str(text).map_err(|e| format!("type catalogue '{name}': {e}"))?;
            entries.insert(name.clone(), parsed);
        }
        let key = if all.is_empty() {
            String::new()
        } else {
            decyra_sdk::sha256_hex(all.as_bytes())
        };
        Ok(Self {
            entries,
            block: settings,
            key,
        })
    }

    /// `model` with its `types.use` replaced by the catalogues' entries
    /// (the first catalogue that has an entry gives it), then its own.
    pub fn apply(&self, model: &Value) -> Value {
        let model = decyra_models::catalogue::with_block_catalogues(model, &self.block);
        decyra_models::catalogue::apply(&model, &self.entries)
    }
}

fn uses(model: &Value) -> Vec<String> {
    decyra_models::catalogue::uses(model)
}
