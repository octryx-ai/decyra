//! A compiled step runs against a fresh frame, without a script engine.
mod calls;
mod check;
mod compiler;
mod control;
mod execute;
mod library;
mod operators;
mod plan;
mod project;
mod wire;
pub use project::Project;

use crate::{lexer::Op, mode::Mode};
use decyra_values::native::{DecyraValue as V, Layout};

/// Native host functions are resolved by literal name at compile time.
pub type Block = std::sync::Arc<dyn Fn(&V) -> Result<V, String> + Send + Sync>;
pub type Blocks = std::collections::BTreeMap<String, Block>;

pub struct Program {
    layout: Layout,
    schema: Vec<Option<crate::typed::TypeDef>>,
    code: Vec<Instruction>,
    mode: Mode,
    outputs: Option<Vec<(String, usize)>>,
    keep_blank: bool,
}

struct Instruction {
    entry: usize,
    column: usize,
    action: Action,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Root {
    Binding(usize),
    Local(usize),
    Event,
    Meta,
    Node(String),
}

enum Action {
    Constant(V),
    Put(String, bool),
    Block(String, Block),
    Initial(usize),
    Library(std::sync::Arc<library::Body>, usize),
    Call(calls::Function, usize),
    Read(Root, Vec<String>),
    Store(usize),
    Coerce(usize),
    Binary(Op),
    Negate,
    IsBlank,
    Truth,
    Not,
    Jump(usize),
    Unless(usize),
    ShortCircuit(bool, usize),
    Begin(execute::iteration::KindOfLoop, usize),
    Yield,
    Next(usize, bool),
    Save,
    Release(usize),
    Matches(usize),
    NoMatch,
    Try(usize),
    Commit(usize),
    StopIf,
}

#[derive(Clone, Copy)]
pub struct Limits {
    pub instructions: usize,
    pub stack: usize,
    pub text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instructions: 1_000_000,
            stack: 256,
            text_bytes: 1_048_576,
        }
    }
}

impl Program {
    pub fn instruction_count(&self) -> usize {
        self.code.len()
    }
}

enum Fault {
    Formula(String),
    Limit(&'static str),
}

impl From<String> for Fault {
    fn from(message: String) -> Self {
        Self::Formula(message)
    }
}

impl From<&str> for Fault {
    fn from(message: &str) -> Self {
        Self::Formula(message.into())
    }
}

impl Program {
    pub fn used_blocks(&self) -> std::collections::BTreeSet<String> {
        let mut names = std::collections::BTreeSet::new();
        for instruction in &self.code {
            match &instruction.action {
                Action::Block(name, _) => {
                    names.insert(name.clone());
                }
                Action::Library(body, _) => match body.as_ref() {
                    library::Body::Model(name, _, _) => {
                        names.insert(name.clone());
                    }
                    library::Body::Formula(p, _) => names.extend(p.used_blocks()),
                },
                _ => {}
            }
        }
        names
    }
}

#[cfg(not(feature = "legacy-rhai"))]
pub(crate) mod help;

impl Program {
    pub fn reads_event(&self) -> bool {
        self.code.iter().any(|i| match &i.action {
            Action::Read(Root::Event, _) => true,
            Action::Library(body, _) => matches!(body.as_ref(),
                library::Body::Formula(p, _) if p.reads_event()),
            _ => false,
        })
    }

    pub fn dependencies(&self) -> std::collections::BTreeSet<&str> {
        self.code
            .iter()
            .filter_map(|instruction| match &instruction.action {
                Action::Read(Root::Node(id), _) => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }
}
