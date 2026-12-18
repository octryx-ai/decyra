//! A model block as a reader sees it (`fuzzy`: inputs, terms with their
//! curves, results, rules; `classify`: rows; `matrix_filter`: filters), from
//! the same settings and documents a block is built from. For views and
//! documentation: nothing is run on a case.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::Fallible;
use crate::block::Documents;

/// The display form of the model of a block of `kind` with `settings`.
pub fn view(
    kind: &str,
    settings: &Map<String, Value>,
    documents: Documents<'_>,
) -> Fallible<Value> {
    let model = crate::block::model(settings, documents)?;
    match kind {
        "classify" => crate::classify::view(&model),
        "fuzzy" => crate::fuzzy::view(&model),
        "matrix_filter" => {
            let model = crate::catalogue::with_block_catalogues(&model, settings);
            let mut catalogues = BTreeMap::new();
            for name in crate::catalogue::uses(&model) {
                let path = format!("decyra-compiled/type-catalogs/{name}.json");
                let found = documents(&path)?;
                catalogues.insert(name, found.as_object().cloned().unwrap_or_default());
            }
            crate::matrix_filter::view(&crate::catalogue::apply(&model, &catalogues))
        }
        other => Err(format!("no view of a `{other}` block")),
    }
}
