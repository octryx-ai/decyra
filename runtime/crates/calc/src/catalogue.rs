//! The types a set takes from its type catalogues (`availableTypes`,
//! `typeCatalogs`): for each name it assigns, reads or outputs and does not
//! declare. A scope's local name takes the type of the name written in the
//! scope (`x` for `x_u15`), unless the scope declares it.

use std::collections::{BTreeMap, BTreeSet};

use crate::config::{Expanded, Files, FormulaConfig};
use crate::set::Entry;
use crate::typed::TypeDef;

/// The catalogue types of the names `x` mentions that `declared` lacks.
pub fn types(
    config: &FormulaConfig,
    x: &Expanded,
    declared: &BTreeMap<String, TypeDef>,
    files: Files<'_>,
) -> Result<BTreeMap<String, TypeDef>, String> {
    let available = available(config, files)?;
    if available.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut out = BTreeMap::new();
    for name in mentioned(config, x) {
        if declared.contains_key(&name) {
            continue;
        }
        let written = x.locals.get(&name).unwrap_or(&name);
        if let Some(def) = available.get(written) {
            out.insert(name, def.clone());
        }
    }
    Ok(out)
}

/// The names the set assigns, reads (free names of its formulas) or outputs.
fn mentioned(config: &FormulaConfig, x: &Expanded) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = config.outputs.iter().flatten().cloned().collect();
    for entry in &x.entries {
        let text = match entry {
            Entry::Assign { name, formula } => {
                names.insert(name.clone());
                formula
            }
            Entry::StopIf(text) => text,
        };
        if let Ok(expr) = crate::parser::parse(text) {
            names.extend(crate::names::free(&expr));
        }
    }
    names
}

/// `availableTypes`, then each file of `typeCatalogs`; the first wins.
fn available(
    config: &FormulaConfig,
    files: Files<'_>,
) -> Result<BTreeMap<String, TypeDef>, String> {
    let mut all = config.available_types.clone();
    for path in &config.type_catalogs {
        let text = files(path)?;
        let value = decyra_model::data_file::parse(path, &text)
            .map_err(|e| format!("type catalogue '{path}': {e}"))?;
        let defs =
            crate::typed::types(value).map_err(|e| format!("type catalogue '{path}': {e}"))?;
        for (name, def) in defs {
            all.entry(name).or_insert(def);
        }
    }
    Ok(all)
}
