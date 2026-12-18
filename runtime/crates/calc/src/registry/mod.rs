//! The one table of formula functions: name, typed parameters, result,
//! blank behaviour, description, examples, implementation, origin and
//! version. The type check, the translator, the generated documentation
//! (`docs/formula/functions.md`) and the catalog all read it.

mod build;
mod convert;
mod lists;
mod logic;
mod math;
mod matrix;
mod packs;
mod structure;

use std::sync::LazyLock;

use serde_json::Value;

use crate::lexer::Error;
use crate::mode::Mode;
use crate::parser::Expr;
use crate::translate::{Code, Translator};

pub use build::func;

/// What a value is, as far as it is known at load time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ty {
    Number,
    Text,
    Boolean,
    List,
    Record,
    Matrix,
    /// A reference, or a result that depends on one: checked at run time.
    Any,
}

impl Ty {
    pub fn name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Text => "text",
            Self::Boolean => "boolean",
            Self::List => "list",
            Self::Record => "record",
            Self::Matrix => "matrix",
            Self::Any => "any",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Number,
            Self::Text,
            Self::Boolean,
            Self::List,
            Self::Record,
            Self::Matrix,
            Self::Any,
        ]
        .into_iter()
        .find(|t| t.name() == name)
    }
}

/// How often a parameter is given.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Arity {
    Required,
    /// May be left out; the Rhai literal is used instead.
    Optional(String),
    /// Any number of further arguments of this type (at least one).
    Variadic,
    /// Any number of further arguments of this type, also none.
    Rest,
    /// A `LAMBDA` with these parameter names.
    Lambda(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: Ty,
    pub arity: Arity,
}

/// Builds a call whose arguments the generic path cannot translate
/// (control flow, bindings, lambdas).
pub type Special = fn(&mut Translator<'_>, &[Expr], usize) -> Result<Code, Error>;

#[derive(Clone)]
pub enum Impl {
    /// A registered native function, called with the arguments in order.
    Native(&'static str),
    /// A registered native function, called with the arguments as one list.
    NativeList(&'static str),
    /// Compiled by the translator; the text says into what.
    Special(Special, &'static str),
    /// A library function's Rhai body over its parameter names.
    Rhai(String),
    /// A library function written as a formula over its parameters.
    Formula(String),
    /// A block of the bundle (`run_block`), given the arguments as a record
    /// by parameter name.
    Block(String),
    /// A library function written as a formula set over its parameters
    /// (`{"set": …, "outputs": […]}` as JSON text, `crate::library_set`).
    Set(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Origin {
    Platform,
    Library(String),
}

#[derive(Clone, Debug)]
pub struct Example {
    pub formula: String,
    pub result: Value,
}

#[derive(Clone)]
pub struct Function {
    pub name: String,
    pub category: String,
    pub params: Vec<Param>,
    pub returns: Ty,
    /// The result is always a float at run time (`to_num`): such values
    /// may use Rhai's own operators.
    pub float: bool,
    pub blank: String,
    pub description: String,
    pub examples: Vec<Example>,
    /// Saved cases (`<suite>` or `<suite>/<case>`, `*` for any text) that call
    /// the function, its evidence where it has no inline example.
    pub tests: Vec<String>,
    pub implementation: Impl,
    /// The native method that changes a matrix variable in place, for
    /// `m: F(m, …)` in a formula set.
    pub in_place: Option<&'static str>,
    /// The signature as documented, where the parameters alone do not
    /// show it (`LET(name, value, …, result)`).
    pub shown: Option<String>,
    pub origin: Origin,
    pub version: String,
    /// The mode a library formula runs in: its own, or (`None`,
    /// `callerMode`) the one of the step that calls it.
    pub mode: Option<Mode>,
    /// A library formula's `maxExprDepth`: how deep its body may nest.
    pub depth: Option<usize>,
    /// The unit a function belongs to when it is unit-local (a `functions.yaml`
    /// beside a `calc.yaml`): visible only to that unit's formulas, where it
    /// wins over a project library function of the same name. `None` for a
    /// project library or platform function.
    pub scope: Option<String>,
}

impl Function {
    /// Fewest and most arguments.
    pub fn arity(&self) -> (usize, usize) {
        let required = (self.params.iter())
            .filter(|p| matches!(p.arity, Arity::Required | Arity::Lambda(_)))
            .count();
        if self.params.iter().any(|p| p.arity == Arity::Variadic) {
            return (required + 1, usize::MAX);
        }
        if self.params.iter().any(|p| p.arity == Arity::Rest) {
            return (required, usize::MAX);
        }
        (required, self.params.len())
    }

    /// The parameter argument `i` fills; the variadic one repeats.
    pub fn param_at(&self, i: usize) -> Option<&Param> {
        self.params.get(i).or_else(|| {
            (self.params.iter()).rfind(|p| matches!(p.arity, Arity::Variadic | Arity::Rest))
        })
    }

    /// `ROUND(x, [digits])`, `MIN(number, …)`, `MAP(list, LAMBDA(x, …))`.
    pub fn signature(&self) -> String {
        if let Some(shown) = &self.shown {
            return shown.clone();
        }
        let params: Vec<String> = (self.params.iter())
            .map(|p| match &p.arity {
                Arity::Required => p.name.clone(),
                Arity::Optional(_) => format!("[{}]", p.name),
                Arity::Variadic => format!("{}, …", p.name),
                Arity::Rest => format!("[{}, …]", p.name),
                Arity::Lambda(names) => format!("LAMBDA({}, …)", names.join(", ")),
            })
            .collect();
        format!("{}({})", self.name, params.join(", "))
    }
}

static PLATFORM: LazyLock<Vec<Function>> = LazyLock::new(|| {
    let mut all = logic::functions();
    all.extend(math::functions());
    all.extend(structure::functions());
    all.extend(lists::functions());
    all.extend(matrix::functions());
    all.extend(packs::functions());
    all.extend(convert::functions());
    all
});

/// Every platform function, in documentation order.
pub fn platform() -> &'static [Function] {
    &PLATFORM
}

/// The platform function `name` (upper case).
pub fn find(name: &str) -> Option<&'static Function> {
    PLATFORM.iter().find(|f| f.name == name)
}

/// Categories in documentation order.
pub const CATEGORIES: [&str; 8] = [
    "logic",
    "math",
    "text",
    "date",
    "structure",
    "lists",
    "matrix",
    "convert",
];
