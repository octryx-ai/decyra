//! Rhai runtime: one engine per program; scripts and expressions are
//! compiled to ASTs at load time. Evaluation runs inline with operation
//! limits; a per-thread deadline stops long runs via the progress hook.

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

use rhai::{AST, Dynamic, Engine, EvalAltResult, Scope};
use serde_json::Value;

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

pub struct Scripts {
    engine: Engine,
    /// Values of `memo(key, || expr)`, kept for this engine (revision).
    memo: std::sync::Arc<crate::memo::Memo>,
    /// Function resolutions of each AST, kept between its runs.
    resolutions: crate::resolutions::Resolutions,
    /// The blocks scripts call by name (`run_block`), set once after load.
    pub(crate) blocks: crate::calls::Slot,
    /// Each AST lowered for the bytecode VM (feature `grain`).
    #[cfg(feature = "grain")]
    programs: crate::grain::Programs,
}

/// Limits of every script engine of the process. The defaults suit
/// realtime work; a job server may raise them (the node deadline still
/// applies).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptLimits {
    pub operations: u64,
    pub string_bytes: usize,
    /// Elements of one array or map.
    pub items: usize,
    /// Nested function calls (recursion included).
    pub call_levels: usize,
    /// Nesting of one expression at the top level; inside a function body
    /// half of it (Rhai's two limits, kept in the ratio they had).
    pub expr_depth: usize,
}

impl Default for ScriptLimits {
    fn default() -> Self {
        Self {
            operations: 50_000_000,
            string_bytes: 1 << 20,
            items: 100_000,
            call_levels: 32,
            expr_depth: 128,
        }
    }
}

static LIMITS: OnceLock<ScriptLimits> = OnceLock::new();

/// Sets the limits once, before the first engine is built; false when
/// they were already set.
pub fn set_script_limits(limits: ScriptLimits) -> bool {
    LIMITS.set(limits).is_ok()
}

impl Default for Scripts {
    fn default() -> Self {
        Self::new()
    }
}

impl Scripts {
    /// An engine with the given function packages registered.
    pub fn with_packages(packages: &[std::sync::Arc<dyn crate::ScriptPackage>]) -> Self {
        let mut scripts = Self::new();
        for package in packages {
            package.register(&mut scripts.engine);
        }
        scripts
    }

    /// An engine with the limits of the process (`set_script_limits`).
    pub fn new() -> Self {
        Self::with_limits(LIMITS.get().copied().unwrap_or_default())
    }

    pub fn with_limits(limits: ScriptLimits) -> Self {
        let mut engine = Engine::new();
        // No optimizer: it substitutes global module constants (e.g. `e` of a
        // function package) for local variables of the same name in function
        // call arguments. Measured: no speed difference on 600 expressions.
        engine.set_optimization_level(rhai::OptimizationLevel::None);
        // No string interner: it is one lock for the whole engine, taken for
        // every `${…}` string, loop variable and more, and Rhai sleeps 10 ms
        // when it is taken; every concurrent run waited on it.
        engine.set_max_strings_interned(0);
        crate::ieee::register(&mut engine);
        crate::table::register(&mut engine);
        crate::recover::register(&mut engine);
        crate::log::register(&mut engine);
        crate::random::register(&mut engine);
        let memo = std::sync::Arc::default();
        crate::memo::register(&mut engine, &memo);
        crate::defaults::register(&mut engine);
        crate::loose::register(&mut engine);
        crate::matrix::register(&mut engine);
        crate::fieldmap::register(&mut engine);
        let blocks = crate::calls::Slot::default();
        crate::calls::register(&mut engine, &blocks);
        engine
            .set_max_operations(limits.operations)
            .set_max_call_levels(limits.call_levels)
            .set_max_expr_depths(limits.expr_depth, limits.expr_depth / 2)
            .set_max_string_size(limits.string_bytes)
            .set_max_array_size(limits.items)
            .set_max_map_size(limits.items)
            .disable_symbol("eval");
        // The deadline is read every 1024 operations; Rhai calls the hook only then
        // (fork: `on_progress_every`), not on every operation.
        engine.on_progress_every(1024, |_| {
            let expired = DEADLINE.with(|d| d.get().is_some_and(|at| Instant::now() >= at));
            expired.then(|| Dynamic::from("deadline exceeded"))
        });
        Self {
            engine,
            memo,
            resolutions: crate::resolutions::Resolutions::default(),
            blocks,
            #[cfg(feature = "grain")]
            programs: crate::grain::Programs::default(),
        }
    }

    /// Raises the expression depth (a bundle's `maxExprDepth`) when it is
    /// above the process limit; never lowers it.
    pub fn raise_expr_depth(&mut self, depth: usize) {
        if depth > self.engine.max_expr_depth() {
            self.engine.set_max_expr_depths(depth, depth / 2);
        }
    }

    /// The expression depth at the top level.
    pub fn expr_depth(&self) -> usize {
        self.engine.max_expr_depth()
    }

    /// What `memo` keeps for this engine.
    pub fn memo(&self) -> &crate::memo::Memo {
        &self.memo
    }

    /// Makes the given scripts importable by name (`import "name" as m;`).
    pub fn set_libraries(&mut self, sources: std::collections::HashMap<String, String>) {
        self.engine
            .set_module_resolver(crate::libraries::Libraries::new(sources));
    }

    /// Compiles a script; its imports are resolved now and embedded.
    pub fn compile(&self, source: &str) -> Result<AST, String> {
        self.engine
            .compile_into_self_contained(&Scope::new(), source)
            .map_err(|e| e.to_string())
    }

    /// As `compile`, parsed with expressions up to `depth` levels deep when
    /// that is above this engine's depth (a step's `maxExprDepth`). The
    /// depth is checked only while parsing, so a parse-only engine with the
    /// same parse settings compiles the AST this engine then runs.
    pub fn compile_with_depth(&self, source: &str, depth: usize) -> Result<AST, String> {
        if depth <= self.engine.max_expr_depth() {
            return self.compile(source);
        }
        let mut parser = Engine::new_raw();
        parser.set_optimization_level(rhai::OptimizationLevel::None);
        parser.set_max_strings_interned(0);
        parser
            .set_max_expr_depths(depth, depth / 2)
            .set_max_string_size(self.engine.max_string_size())
            .disable_symbol("eval");
        parser.compile(source).map_err(|e| e.to_string())
    }

    pub fn compile_expression(&self, source: &str) -> Result<AST, String> {
        self.engine
            .compile_expression(source)
            .map_err(|e| e.to_string())
    }

    /// Evaluates a script or expression against `scope`.
    pub fn eval(&self, ast: &AST, scope: &mut Scope, deadline: Instant) -> Result<Value, String> {
        let output = self.eval_dynamic(ast, scope, deadline)?;
        json(&output)
    }

    pub fn eval_bool(
        &self,
        ast: &AST,
        scope: &mut Scope,
        deadline: Instant,
    ) -> Result<bool, String> {
        let output = self.eval_dynamic(ast, scope, deadline)?;
        output
            .as_bool()
            .map_err(|kind| format!("condition returned {kind} instead of a boolean"))
    }

    /// Evaluates to a Rhai value, without converting to JSON.
    pub fn eval_dynamic(
        &self,
        ast: &AST,
        scope: &mut Scope,
        deadline: Instant,
    ) -> Result<Dynamic, String> {
        // A block a script calls (`run_block`) evaluates its templates
        // inside the script's run: the outer deadline comes back after it.
        let outer = DEADLINE.with(|d| d.replace(Some(deadline)));
        let result = self.run(ast, scope);
        DEADLINE.with(|d| d.set(outer));
        result.map_err(|error| match *error {
            EvalAltResult::ErrorTerminated(..) => "deadline exceeded".to_owned(),
            other => other.to_string(),
        })
    }
}

impl Scripts {
    /// On the bytecode VM in a grain build, else on the AST interpreter with
    /// the AST's kept resolutions.
    fn run(&self, ast: &AST, scope: &mut Scope) -> Result<Dynamic, Box<EvalAltResult>> {
        #[cfg(feature = "grain")]
        if crate::grain::enabled() {
            let program = self.programs.program(ast);
            return crate::grain::eval(&self.engine, &program, scope);
        }
        let mut cache = self.resolutions.take(ast);
        let result = (self.engine).eval_ast_with_scope_and_cache::<Dynamic>(scope, ast, &mut cache);
        self.resolutions.put(ast, cache);
        result
    }
}

/// The deadline of the script run on this thread, if one runs.
pub(crate) fn deadline() -> Option<Instant> {
    DEADLINE.with(Cell::get)
}

/// Scope with every top-level context field as a constant.
pub fn scope(context: &Value) -> Result<Scope<'static>, String> {
    let mut scope = Scope::new();
    if let Value::Object(fields) = context {
        for (name, value) in fields {
            scope.push_constant_dynamic(name.clone(), dynamic(value)?);
        }
    }
    Ok(scope)
}

pub use decyra_values::convert::{dynamic, json, shared};
