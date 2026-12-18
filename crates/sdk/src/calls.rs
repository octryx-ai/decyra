//! Blocks a script calls by name: `run_block("risk_unit", input)` runs a block
//! compiled at load (`blocks` of a `kind: Script`) on a value of the
//! running script, without leaving it — no step boundary, no hand-over of
//! the script's state. `block("risk_unit")` gives a handle that skips the name
//! lookup (`h.run(input)`). The block sees `input` as its only root
//! (`from: "${input}"`); it must be synchronous (a native block with
//! `Node::run_in_script`, by default its `run_value`). A block can also be
//! a script (`unit.rs`): it runs on `input` with its own data, inside the
//! caller's run.

mod unit;

pub use unit::{MAX_SCRIPT_BLOCK_DEPTH, ScriptUnit};

use std::sync::{Arc, OnceLock, Weak};

use rhai::{Dynamic, EvalAltResult, ImmutableString, Scope};
use rustc_hash::FxHashMap;

use crate::eval::Eval;
use crate::module::Node;
use crate::scripts::Scripts;

/// The blocks of a revision's engine, set once after they are compiled
/// (they are compiled with the engine, so they cannot exist before it).
pub(crate) type Slot = Arc<OnceLock<Blocks>>;

pub(crate) struct Blocks {
    /// The engine the blocks evaluate their templates with; weak, as the
    /// engine holds these blocks.
    scripts: Weak<Scripts>,
    nodes: FxHashMap<ImmutableString, Handle>,
}

/// A compiled block, as scripts hold it.
#[derive(Clone)]
pub struct Handle {
    name: ImmutableString,
    target: Target,
}

#[derive(Clone)]
enum Target {
    Node(Arc<dyn Node>),
    Script(Arc<ScriptUnit>),
}

/// What a script block is: a native block or a script.
pub enum Callable {
    Node(Box<dyn Node>),
    Script(ScriptUnit),
}

type Out<T> = Result<T, Box<EvalAltResult>>;

impl Scripts {
    /// Makes `nodes` callable from every script of this engine; once per
    /// engine.
    pub fn set_blocks(
        self: &Arc<Self>,
        nodes: impl IntoIterator<Item = (String, Box<dyn Node>)>,
    ) -> Result<(), String> {
        let callables = nodes.into_iter().map(|(n, node)| (n, Callable::Node(node)));
        self.set_callables(callables)
    }

    /// Makes native blocks and scripts callable by name from every script
    /// of this engine; once per engine.
    pub fn set_callables(
        self: &Arc<Self>,
        callables: impl IntoIterator<Item = (String, Callable)>,
    ) -> Result<(), String> {
        let nodes = (callables.into_iter())
            .map(|(name, callable)| {
                let name = ImmutableString::from(name);
                let target = match callable {
                    Callable::Node(node) => Target::Node(Arc::from(node)),
                    Callable::Script(unit) => Target::Script(Arc::new(unit)),
                };
                (name.clone(), Handle { name, target })
            })
            .collect();
        let blocks = Blocks {
            scripts: Arc::downgrade(self),
            nodes,
        };
        self.blocks
            .set(blocks)
            .map_err(|_| "the script blocks are set already".to_owned())
    }
}

pub(crate) fn register(engine: &mut rhai::Engine, slot: &Slot) {
    let (by_name, lookup) = (slot.clone(), slot.clone());
    let (run_slot, method_slot) = (slot.clone(), slot.clone());
    engine
        .register_type_with_name::<Handle>("block")
        .register_fn("block", move |name: ImmutableString| -> Out<Handle> {
            Ok(handle(&lookup, &name)?.clone())
        })
        .register_fn(
            "run_block",
            move |name: ImmutableString, input: Dynamic| -> Out<Dynamic> {
                let handle = handle(&by_name, &name)?.clone();
                run(&run_slot, &handle, input)
            },
        )
        .register_fn(
            "run",
            move |h: &mut Handle, input: Dynamic| -> Out<Dynamic> { run(&method_slot, h, input) },
        );
}

fn handle<'a>(slot: &'a Slot, name: &str) -> Out<&'a Handle> {
    (slot.get())
        .and_then(|blocks| blocks.nodes.get(name))
        .ok_or_else(|| format!("no script block '{name}' (blocks of kind: Script)").into())
}

fn run(slot: &Slot, handle: &Handle, input: Dynamic) -> Out<Dynamic> {
    let name = &handle.name;
    let scripts = (slot.get())
        .and_then(|blocks| blocks.scripts.upgrade())
        .ok_or("script blocks are not loaded")?;
    let deadline = crate::scripts::deadline().ok_or("run_block outside of a script run")?;
    let node = match &handle.target {
        Target::Node(node) => node,
        Target::Script(unit) => {
            return (unit.run(&scripts, input, deadline))
                .map_err(|e| format!("block '{name}' (script '{}'): {e}", unit.script()).into());
        }
    };
    let mut scope = Scope::new();
    scope.push_constant_dynamic("input", input);
    let mut ev = Eval::new(&scripts, scope, deadline);
    match node.run_in_script(&mut ev) {
        Some(result) => result.map_err(|e| format!("block '{name}': {e}").into()),
        None => Err(format!("block '{name}' cannot run inside a script (not synchronous)").into()),
    }
}
