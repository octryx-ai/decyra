//! A script as a block (`{rhai: {scriptRef, data, settings}}` in `blocks` of
//! a `kind: Script`): its AST is compiled once per revision, its data and
//! settings are built once and shared by every call. A call pushes three or
//! four constants and evaluates the AST inside the caller's run, under the
//! caller's deadline — no step, no copy of the data.

use std::cell::Cell;
use std::sync::Arc;
use std::time::Instant;

use rhai::{AST, Dynamic, Scope};
use serde_json::Value;

use crate::scripts::Scripts;
use crate::table::{Fields, Table};

/// Script blocks nested in one run at most. A cycle the load check cannot
/// see (a name built at run time) stops here instead of exhausting the stack.
pub const MAX_SCRIPT_BLOCK_DEPTH: u32 = 16;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// A compiled script the scripts of a revision call by name.
pub struct ScriptUnit {
    script: String,
    ast: AST,
    /// `nodes`: the unit's own data by name, a record over shared values.
    nodes: Dynamic,
    settings: Dynamic,
    /// Whether the source names `input` and `event`; only a script that
    /// reads both pays for a copy of the input.
    reads: (bool, bool),
}

impl ScriptUnit {
    /// The unit of the script resource `script` (`source` compiled to
    /// `ast`), with its data values by name (names unique) and settings.
    pub fn new(
        script: &str,
        source: &str,
        ast: AST,
        mut data: Vec<(String, Dynamic)>,
        settings: &Value,
    ) -> Self {
        data.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let fields = Fields::new(data.iter().map(|(name, _)| name.as_str()));
        let values = data.into_iter().map(|(_, value)| Some(value)).collect();
        Self {
            script: script.to_owned(),
            ast,
            nodes: Table::record(fields, Arc::new(values)),
            settings: Table::of(settings),
            reads: (names(source, "input"), names(source, "event")),
        }
    }

    /// The script resource the unit runs.
    pub fn script(&self) -> &str {
        &self.script
    }

    /// Runs the script on `input`; `event` is the same value.
    pub(super) fn run(
        &self,
        scripts: &Scripts,
        input: Dynamic,
        deadline: Instant,
    ) -> Result<Dynamic, String> {
        let _depth = Depth::enter()?;
        let mut scope = Scope::new();
        match self.reads {
            (true, true) => {
                scope.push_constant_dynamic("event", input.clone());
                scope.push_constant_dynamic("input", input);
            }
            (false, true) => {
                scope.push_constant_dynamic("event", input);
            }
            _ => {
                scope.push_constant_dynamic("input", input);
            }
        }
        scope.push_constant_dynamic("settings", self.settings.clone());
        scope.push_constant_dynamic("nodes", self.nodes.clone());
        scripts.eval_dynamic(&self.ast, &mut scope, deadline)
    }
}

/// Whether `word` occurs in `source` as a whole identifier (comments and
/// strings included: reading too much only costs a copy).
fn names(source: &str, word: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    source.match_indices(word).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let after = source[at + word.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// One level of script-block nesting on this thread, left on drop (also
/// when the script fails).
struct Depth;

impl Depth {
    fn enter() -> Result<Self, String> {
        let depth = DEPTH.with(Cell::get) + 1;
        if depth > MAX_SCRIPT_BLOCK_DEPTH {
            return Err(format!(
                "script blocks nested deeper than {MAX_SCRIPT_BLOCK_DEPTH} (a cycle?)"
            ));
        }
        DEPTH.with(|d| d.set(depth));
        Ok(Self)
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get() - 1));
    }
}
