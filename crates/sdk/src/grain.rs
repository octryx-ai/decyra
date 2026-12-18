//! Rhai Grain (feature `grain`): with `DECYRA_SCRIPT_VM=grain`, scripts and
//! expressions run on the Rhai fork's bytecode VM instead of its AST
//! interpreter, with the same engine, functions, limits and deadline. Each
//! AST is lowered once, on its first run, and its program kept like its
//! function resolutions. Off by default: the VM lacks the fork's fixes for
//! library calls and closures.

use std::sync::{Mutex, OnceLock, PoisonError};

use rhai::grain::{Compiler, SharedProgram, Vm};
use rhai::{AST, Dynamic, Engine, EvalAltResult, Module, Scope, Shared};
use rustc_hash::FxHashMap;

/// Programs per engine before the cache starts over (ASTs compiled at run
/// time, e.g. by a module, would otherwise add entries without end).
const MAX_PROGRAMS: usize = 8192;

/// Whether scripts run on the VM: `DECYRA_SCRIPT_VM=grain`, read once.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("DECYRA_SCRIPT_VM").is_ok_and(|vm| vm == "grain");
        tracing::info!(
            vm = if on { "grain" } else { "ast" },
            "scripts run on this Rhai VM"
        );
        on
    })
}

#[derive(Default)]
pub(crate) struct Programs {
    by_ast: Mutex<FxHashMap<usize, Lowered>>,
}

/// One AST's program. `lib` keeps the AST's functions alive, so their
/// address names this AST: one later at the same address but with other
/// functions is lowered anew (an AST without functions has its own empty
/// library too).
struct Lowered {
    lib: Shared<Module>,
    program: SharedProgram,
}

impl Programs {
    /// The program of `ast`, lowered on its first run.
    pub(crate) fn program(&self, ast: &AST) -> SharedProgram {
        let key = std::ptr::from_ref(ast) as usize;
        let same = |l: &Lowered| Shared::ptr_eq(&l.lib, ast.shared_lib());
        {
            let by_ast = self.by_ast.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(lowered) = by_ast.get(&key).filter(|l| same(l)) {
                return Shared::clone(&lowered.program);
            }
        }
        let program = Compiler::new().compile(ast).into_shared();
        let lowered = Lowered {
            lib: Shared::clone(ast.shared_lib()),
            program: Shared::clone(&program),
        };
        let mut by_ast = self.by_ast.lock().unwrap_or_else(PoisonError::into_inner);
        if by_ast.len() >= MAX_PROGRAMS && !by_ast.contains_key(&key) {
            by_ast.clear();
        }
        by_ast.insert(key, lowered);
        program
    }
}

/// Runs `program` against `scope`. A program that hands its closures to
/// native functions (`memo`, `map`, …) gets them registered for the run.
pub(crate) fn eval(
    engine: &Engine,
    program: &SharedProgram,
    scope: &mut Scope,
) -> Result<Dynamic, Box<EvalAltResult>> {
    let mut vm = Vm::new(engine);
    if program.makes_fn_pointers() {
        vm.eval_with_callbacks(scope, program)
    } else {
        vm.eval_with_scope(scope, program)
    }
}
