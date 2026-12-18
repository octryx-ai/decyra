//! Formulas and formula sets evaluated without the processor: a step
//! configuration (`{"formula": …}` or `{"set": …}`, or one formula text)
//! compiled once with the library of a bundle's files, then run on records
//! (`event`, and steps by name under `nodes`), as often as needed. With
//! `Calc::with_blocks` (e.g. the model blocks of `decyra_models::block`)
//! `BLOCK(…)` and a set's `block` entries run as in the processor.

use std::collections::BTreeMap;

use rhai::{AST, Dynamic, Scope};
use serde_json::{Value, json};

use crate::engine::Calc;
use crate::typed::{self, TypeDef, Types};

/// The time examples run at (`meta.now`, epoch milliseconds): 2026-12-09
/// 00:00 UTC, so `NOW()` has a documented result.
pub const EXAMPLE_NOW: i64 = 1_796_774_400_000;

/// A compiled formula or formula set.
pub struct Compiled {
    ast: AST,
    types: Option<Types>,
}

/// A translated program, kept for a package instead of the formula text:
/// the Rhai source, the raw type definitions it runs with, and the engine
/// depth it needs. `serde` round-trips it.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub source: String,
    #[serde(default)]
    pub types: BTreeMap<String, TypeDef>,
    pub depth: usize,
}

#[cfg(feature = "native-inputs")]
fn input(value: &Value) -> Result<Dynamic, String> {
    let native = decyra_values::DecyraValue::from(value);
    decyra_values::Table::from_native_input(&native)
}

#[cfg(not(feature = "native-inputs"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "Keep both input adapters interchangeable"
)]
fn input(value: &Value) -> Result<Dynamic, String> {
    Ok(decyra_values::Table::of(value))
}

impl Calc {
    /// Compiles a step configuration with the library of `files` (a
    /// bundle's text files by path); a wrong formula is the error, with its
    /// column.
    pub fn compile(
        &mut self,
        step: &Value,
        files: &BTreeMap<String, String>,
    ) -> Result<Compiled, String> {
        let ask = |name: &str| self.block_ports(name);
        let blocks = if self.has_blocks() {
            crate::config::Blocks::Known(&ask)
        } else {
            crate::config::Blocks::Unknown
        };
        let (source, types, depth) = crate::api::step_program_with(step, files, blocks)?;
        let engine = self.engine_mut();
        if depth > engine.max_expr_depth() {
            engine.set_max_expr_depths(depth, depth / 2);
        }
        let ast = engine
            .compile_into_self_contained(&Scope::new(), &source)
            .map_err(|e| e.to_string())?;
        Ok(Compiled {
            ast,
            types: (!types.is_empty()).then_some(types),
        })
    }

    /// The translated program of a step (the Rhai source, its type
    /// definitions and the depth), with the engine's blocks for the block
    /// ports; for a package. Not renamed.
    pub fn program(
        &self,
        step: &Value,
        files: &BTreeMap<String, String>,
    ) -> Result<Program, String> {
        let ask = |name: &str| self.block_ports(name);
        let blocks = if self.has_blocks() {
            crate::config::Blocks::Known(&ask)
        } else {
            crate::config::Blocks::Unknown
        };
        let (source, types, depth) = crate::api::step_program_defs_with(step, files, blocks)?;
        Ok(Program {
            source,
            types,
            depth,
        })
    }

    /// Compiles an already-translated `program` (from a package), skipping
    /// translation. The source must match the types' slot layout.
    pub fn compile_program(&mut self, program: &Program) -> Result<Compiled, String> {
        let engine = self.engine_mut();
        if program.depth > engine.max_expr_depth() {
            engine.set_max_expr_depths(program.depth, program.depth / 2);
        }
        let ast = engine
            .compile_into_self_contained(&Scope::new(), &program.source)
            .map_err(|e| e.to_string())?;
        let types = Types::compile(&program.types)?;
        Ok(Compiled {
            ast,
            types: (!program.types.is_empty()).then_some(types),
        })
    }

    /// Runs `compiled` on `event`, with the steps it reads by name in
    /// `nodes` and `now` (epoch milliseconds) as `meta.now`.
    pub fn run(
        &self,
        compiled: &Compiled,
        event: &Value,
        nodes: &serde_json::Map<String, Value>,
        now: i64,
    ) -> Result<Value, String> {
        let mut scope = Scope::new();
        scope.push_constant_dynamic("event", input(event)?);
        scope.push_constant_dynamic("meta", input(&json!({"now": now}))?);
        let nodes: rhai::Map = (nodes.iter())
            .map(|(k, v)| Ok::<_, String>((k.as_str().into(), input(v)?)))
            .collect::<Result<_, _>>()?;
        scope.push_constant_dynamic("nodes", Dynamic::from_map(nodes));
        if let Some(types) = &compiled.types {
            scope.push_dynamic(typed::VAR, Dynamic::from(types.clone()));
        }
        let value: Dynamic = (self.engine())
            .eval_ast_with_scope(&mut scope, &compiled.ast)
            .map_err(|e| e.to_string())?;
        decyra_values::convert::json(&value)
    }

    /// Compiles and runs a step configuration once, on `event`.
    pub fn evaluate(
        &mut self,
        step: &Value,
        files: &BTreeMap<String, String>,
        event: &Value,
    ) -> Result<Value, String> {
        let compiled = self.compile(step, files)?;
        self.run(&compiled, event, &serde_json::Map::new(), EXAMPLE_NOW)
    }

    /// The documented examples of the platform functions (`files` empty) or
    /// of the library functions of `files`, each evaluated: (function,
    /// formula, `None` or why it failed).
    pub fn examples(
        &mut self,
        files: &BTreeMap<String, String>,
    ) -> Result<Vec<(String, String, Option<String>)>, String> {
        let library = crate::library_of(files)?;
        let functions: Vec<&crate::registry::Function> = if files.is_empty() {
            crate::registry::platform().iter().collect()
        } else {
            library.iter().collect()
        };
        let mut out = Vec::new();
        for f in functions {
            for e in &f.examples {
                let failure = match self.evaluate(&json!(e.formula), files, &json!({})) {
                    Ok(value) if value == e.result => None,
                    Ok(value) => Some(format!("expected {}, got {value}", e.result)),
                    Err(why) => Some(why),
                };
                out.push((f.name.clone(), e.formula.clone(), failure));
            }
        }
        Ok(out)
    }
}
