//! Resolve scopes, storage and visible results before lowering expressions.
use super::{Action, Program, compiler::Compiler};
use crate::lexer::Tok;
use crate::typed::TypeDef;
use crate::{
    config::{self, Blocks, Files, FormulaConfig},
    mode::Mode,
    parser,
    set::{self, Entry, Parsed},
};
use decyra_values::native::{Layout, SlotType};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

impl Program {
    pub fn compile(step: &Value) -> Result<Self, String> {
        Self::compile_with(step, &|path| Err(format!("missing file '{path}'")))
    }

    pub fn compile_with(step: &Value, files: Files<'_>) -> Result<Self, String> {
        Self::compile_with_blocks(step, files, &super::Blocks::new())
    }

    pub fn compile_with_blocks(
        step: &Value,
        files: Files<'_>,
        blocks: &super::Blocks,
    ) -> Result<Self, String> {
        let functions = super::library::Functions::default();
        let linker = super::library::Linker::new(&functions, None, blocks);
        Self::compile_project(
            &configuration(step)?,
            files,
            &linker,
            Blocks::Unknown,
            &[],
            None,
        )
    }

    pub(super) fn compile_project(
        config: &FormulaConfig,
        files: Files<'_>,
        linker: &super::library::Linker<'_>,
        ports: Blocks<'_>,
        params: &[String],
        inherited: Option<Mode>,
    ) -> Result<Self, String> {
        let Plan {
            layout,
            schema,
            entries,
            outputs,
            origins,
        } = prepare(config, files, ports, params)?;
        let mode = inherited
            .unwrap_or_else(|| Mode::new(config.numbers, config.compare, config.divide_by_zero));
        let mut compiler = Compiler::new(&layout, config, linker, mode)?;
        for (number, (name, expr)) in entries.into_iter().enumerate() {
            compiler.entry = origins.get(number).copied().unwrap_or(number + 1);
            compiler
                .expression(&expr, 1)
                .map_err(|e| location(compiler.entry, name.as_deref(), &e))?;
            if !mode.loose() {
                super::check::validate(&expr, &layout, name.is_none() && outputs.is_some())
                    .map_err(|e| location(compiler.entry, name.as_deref(), &e))?;
            }
            if let Some(name) = name {
                compiler.emit(
                    expr.col,
                    Action::Store(layout.slot(&name).ok_or("missing slot")?),
                );
            } else if outputs.is_some() {
                compiler.emit(expr.col, Action::StopIf);
            }
        }
        compiler.bind.check()?;
        let code = compiler.code;
        Ok(Self {
            code,
            schema,
            layout,
            outputs,
            mode,
            keep_blank: config.keep_blank,
        })
    }
}

struct Plan {
    schema: Vec<Option<TypeDef>>,
    layout: Layout,
    entries: Vec<Parsed>,
    outputs: Option<Vec<(String, usize)>>,
    origins: Vec<usize>,
}

fn prepare(
    c: &FormulaConfig,
    files: Files<'_>,
    ports: Blocks<'_>,
    params: &[String],
) -> Result<Plan, String> {
    let set = match (&c.formula, &c.set) {
        (Some(text), None) => {
            if !c.types.is_empty() || c.outputs.is_some() || !c.local.is_empty() {
                return Err("types, outputs and local require a set".into());
            }
            return Ok(Plan {
                schema: vec![None; params.len()],
                layout: Layout::new(params.iter().map(|s| (s.clone(), SlotType::Untyped)))?,
                entries: vec![(None, parse(text)?)],
                outputs: None,
                origins: vec![1],
            });
        }
        (None, Some(set)) => set,
        _ => return Err("provide either formula or set".into()),
    };
    if c.outputs.is_some() && !c.local.is_empty() {
        return Err("provide either outputs or local".into());
    }
    let kept = c
        .outputs
        .iter()
        .flatten()
        .chain(c.types.keys())
        .cloned()
        .collect::<Vec<_>>();
    let x = config::entries_with(set, (files, ports), &kept)?;
    let mut types = c.types.clone();
    for (name, def) in &x.types {
        if types.insert(name.clone(), def.clone()).is_some() {
            return Err(format!("duplicate type for {name}"));
        }
    }
    let inferred = crate::typed::derived(&x.derived, &mut types)?;
    types.extend(inferred);
    types.extend(crate::catalogue::types(c, &x, &types, files)?);
    storage(c, x, &types, params)
}
fn storage(
    c: &FormulaConfig,
    mut x: config::Expanded,
    types: &BTreeMap<String, TypeDef>,
    params: &[String],
) -> Result<Plan, String> {
    let (entries, origins) = parse_entries(x.entries, x.origins, x.ordered)?;
    let mut fields = fields(&entries, types)?;
    for param in params {
        if !fields.iter().any(|(key, _)| key == param) {
            fields.push((param.clone(), SlotType::Untyped));
        }
    }
    x.hidden.extend(c.local.iter().cloned());
    let visible = c.outputs.clone().unwrap_or_else(|| {
        fields
            .iter()
            .filter(|(n, _)| !x.hidden.contains(n))
            .map(|(n, _)| n.clone())
            .collect()
    });
    let schema = fields
        .iter()
        .map(|(name, _)| types.get(name).cloned())
        .collect();
    let layout = Layout::new(fields)?;
    let mut outputs = Vec::new();
    for name in visible {
        let slot = layout
            .slot(&name)
            .filter(|_| !x.hidden.contains(&name))
            .ok_or_else(|| format!("unknown or hidden output '{name}'"))?;
        outputs.push((name, slot));
    }
    Ok(Plan {
        layout,
        schema,
        entries,
        outputs: Some(outputs),
        origins,
    })
}

fn parse(text: &str) -> Result<parser::Expr, String> {
    if text.len() > 65_536 {
        return Err("native expression size limit exceeded".into());
    }
    let tokens = crate::lexer::tokens(text).map_err(|e| e.to_string())?;
    // Wide port records are flat. Bound long operator chains independently.
    if tokens.len() > 8192
        || tokens
            .iter()
            .filter(|t| {
                matches!(t.tok, Tok::Op(_) | Tok::Percent | Tok::Dot)
                    || matches!(&t.tok,Tok::Name(w) if w.eq_ignore_ascii_case("in"))
            })
            .count()
            > 1024
    {
        return Err("native expression size limit exceeded".into());
    }
    parser::parse_tokens(tokens).map_err(|e| e.to_string())
}

pub(super) fn configuration(step: &Value) -> Result<FormulaConfig, String> {
    let object;
    let input = if step.is_string() {
        object = serde_json::json!({"formula":step});
        &object
    } else {
        step
    };
    let config: FormulaConfig =
        serde::Deserialize::deserialize(input).map_err(|e: serde_json::Error| e.to_string())?;
    if config
        .max_expr_depth
        .is_some_and(|d| !(2..=256).contains(&d))
    {
        return Err("maxExprDepth must be between 2 and 256".into());
    }
    Ok(config)
}

fn fields(
    entries: &[Parsed],
    types: &BTreeMap<String, TypeDef>,
) -> Result<Vec<(String, SlotType)>, String> {
    let mut names = BTreeSet::new();
    let mut fields = Vec::new();
    for name in entries
        .iter()
        .filter_map(|(n, _)| n.as_ref())
        .chain(types.keys())
    {
        if let Some(reason) = crate::names::reserved(name) {
            return Err(format!("{name}: {reason}"));
        }
        if names.insert(name.clone()) {
            let kind = types
                .get(name)
                .map_or(Ok(SlotType::Untyped), |t| t.slot(name))?;
            fields.push((name.clone(), kind));
        }
    }
    Ok(fields)
}

fn parse_entries(
    items: Vec<Entry>,
    mut origins: Vec<usize>,
    ordered: bool,
) -> Result<(Vec<Parsed>, Vec<usize>), String> {
    let mut entries = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let (name, text) = match item {
            Entry::Assign { name, formula } => (Some(name), formula),
            Entry::StopIf(test) => (None, test),
        };
        let origin = origins.get(index).copied().unwrap_or(index + 1);
        let expr = parse(&text).map_err(|e| location(origin, name.as_deref(), &e))?;
        entries.push((name, expr));
    }
    if !ordered {
        let written: BTreeMap<_, _> = entries
            .iter()
            .zip(&origins)
            .filter_map(|((name, _), i)| Some((name.clone()?, *i)))
            .collect();

        entries = set::order(entries)?;
        origins = entries
            .iter()
            .enumerate()
            .map(|(i, (name, _))| {
                name.as_ref()
                    .and_then(|n| written.get(n))
                    .copied()
                    .unwrap_or(i + 1)
            })
            .collect();
    }
    Ok((entries, origins))
}

fn location(i: usize, name: Option<&str>, e: &str) -> String {
    match name {
        Some(key) => format!("entry {i} '{key}': {e}"),
        None => format!("entry {i}: {e}"),
    }
}
