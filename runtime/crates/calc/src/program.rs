//! A formula or formula set configuration compiled to its Rhai program and
//! the types it runs with.

use crate::config::{self, FormulaConfig};
use crate::depth;
use crate::library;
use crate::mode::Mode;
use crate::registry::Function;
use crate::set::{self, Set};
use crate::translate::Translator;

use crate::typed::Types;

/// The Rhai script of a configuration and the types it runs with, for an
/// engine whose expressions may nest `engine` levels.
pub fn program(
    config: &FormulaConfig,
    library: &[Function],
    (files, blocks): (config::Files<'_>, config::Blocks<'_>),
    engine: usize,
) -> Result<(String, Types, usize), String> {
    let (source, _, types, needs) = build(config, library, (files, blocks), engine)?;
    Ok((source, types, needs))
}

/// As `program`, also the raw type definitions (for a persisted program).
pub fn program_with_defs(
    config: &FormulaConfig,
    library: &[Function],
    (files, blocks): (config::Files<'_>, config::Blocks<'_>),
    engine: usize,
) -> Result<
    (
        String,
        std::collections::BTreeMap<String, crate::typed::TypeDef>,
        usize,
    ),
    String,
> {
    let (source, defs, _, needs) = build(config, library, (files, blocks), engine)?;
    Ok((source, defs, needs))
}

#[allow(clippy::type_complexity)]
fn build(
    config: &FormulaConfig,
    library: &[Function],
    (files, blocks): (config::Files<'_>, config::Blocks<'_>),
    engine: usize,
) -> Result<
    (
        String,
        std::collections::BTreeMap<String, crate::typed::TypeDef>,
        Types,
        usize,
    ),
    String,
> {
    let mode = Mode::new(config.numbers, config.compare, config.divide_by_zero);
    let expanded = (config.set.as_ref())
        .map(|def| config::entries_with(def, (files, blocks), &kept(config)))
        .transpose()?;
    let mut all = config.types.clone();
    if let Some(x) = &expanded {
        for (name, def) in &x.types {
            if all.insert(name.clone(), def.clone()).is_some() {
                return Err(format!("formula set: type of '{name}' twice"));
            }
        }
        // A block result's type from its model, below the set's own.
        let from_blocks = crate::typed::derived(&x.derived, &mut all)?;
        all.extend(from_blocks);
        let catalogue = crate::catalogue::types(config, x, &all, files)?;
        all.extend(catalogue);
    }
    let types = Types::compile(&all)?;
    // A closed unit's step sees its own functions (shadowing project ones).
    let library = library::effective(library, config.unit.as_deref());
    let library = library.as_ref();
    let mut cx = Translator::new(mode, library);
    cx.steps = crate::bind::Bind::new(&config.bind)?.optional(&config.bind_optional);
    if let Some(asked) = config.max_expr_depth
        && !(2..=depth::MOST).contains(&asked)
    {
        return Err(format!(
            "formula: maxExprDepth {asked}: 2 to {}",
            depth::MOST
        ));
    }
    cx.limit = depth::top_level(engine.max(config.max_expr_depth.unwrap_or(0)));
    let body = body(config, expanded, &types, &mut cx)?;
    cx.steps.check()?;
    let (functions, needs) = library::definitions(library, &cx.used, mode)?;
    let modules = crate::delegate::imports(&cx.modules);
    Ok((
        modules + functions.as_str() + body.as_str(),
        all,
        types,
        needs,
    ))
}

/// The Rhai of the step's one formula or of its set (expanded at load).
fn body(
    config: &FormulaConfig,
    expanded: Option<config::Expanded>,
    types: &Types,
    cx: &mut Translator<'_>,
) -> Result<String, String> {
    match (&config.formula, expanded) {
        (Some(_), Some(_)) | (None, None) => Err("formula: give either `formula` or `set`".into()),
        (Some(formula), None) => {
            if !types.is_empty() || config.outputs.is_some() || !config.local.is_empty() {
                return Err("formula: `types`, `outputs` and `local` belong to a `set`".into());
            }
            cx.roots = Some(std::collections::BTreeMap::new());
            let expr = crate::parser::parse(formula).and_then(|e| cx.expr(&e));
            let code = expr.map_err(|e| e.to_string())?;
            crate::roots::wrap(&code, &cx.roots.take().unwrap_or_default(), cx)
                .map_err(|e| e.to_string())
        }
        (None, Some(x)) => {
            if config.outputs.is_some() && !config.local.is_empty() {
                return Err("formula: give `outputs` or `local`, not both".into());
            }
            let mut hidden = x.hidden.clone();
            hidden.extend(config.local.iter().cloned());
            let set = Set {
                entries: x.entries,
                ordered: x.ordered,
                outputs: config.outputs.clone(),
                types,
                hidden: &hidden,
                origins: &x.origins,
                keep_blank: config.keep_blank,
            };
            set::compile(&set, cx)
        }
    }
}

/// The names a scope's `local: auto` leaves to the set: its `outputs` and
/// the names its own `types` declare.
pub fn kept(config: &FormulaConfig) -> Vec<String> {
    let outputs = config.outputs.iter().flatten();
    outputs.chain(config.types.keys()).cloned().collect()
}
