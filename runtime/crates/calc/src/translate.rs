//! Formula to Rhai, with a static type check of what is known at load time.
//! Every operator becomes a `formula_*` call (`runtime.rs`), which checks
//! the run-time types and mixes integers and floats; names bound by `LET`,
//! `LAMBDA` and a formula set are plain Rhai locals (`v_<name>`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::depth;
use crate::functions;
use crate::lexer::Error;
use crate::mode::Mode;
use crate::operators::wanted;
use crate::parser::{Expr, Kind};
use crate::registry::{self, Function, Ty};

pub use crate::depth::{ARRAY_CALL, BLOCK, CALL, IF};
use text::number;
pub use text::string;

mod fields;
mod inline;

pub use fields::Field;
mod text;

/// A translated expression: Rhai source (always a single operand: literal,
/// path, call, block or parenthesized), its type, its column in the formula
/// and the estimated depth of its Rhai source.
pub struct Code {
    pub rhai: String,
    pub ty: Ty,
    pub col: usize,
    pub depth: usize,
    /// Always a float at run time (a typed number, a decimal literal): such
    /// values may use Rhai's own operators.
    pub float: bool,
}

impl Code {
    pub fn new(rhai: String, ty: Ty, col: usize, depth: usize) -> Result<Self, Error> {
        depth::check(depth, depth::top_level(depth::MOST), col)?;
        Ok(Self {
            rhai,
            ty,
            col,
            depth,
            float: false,
        })
    }
}

/// The deepest of `codes`.
pub fn deepest(codes: &[Code]) -> usize {
    codes.iter().map(|c| c.depth).max().unwrap_or(0)
}

pub struct Translator<'a> {
    pub mode: Mode,
    library: &'a [Function],
    /// Name, Rhai variable, static type and whether it is always a float.
    locals: Vec<(String, String, Ty, bool)>,
    temps: usize,
    /// Library functions the translation calls.
    pub used: BTreeSet<String>,
    /// Modules called directly (`delegate.rs`), by path: their local name.
    pub modules: BTreeMap<String, String>,
    /// Paths may start only at locals (the body of a library function).
    pub pure: bool,
    /// `LET` names get their value's static type (`bindings.rs`); off
    /// while a `LET` is translated again without them.
    pub let_types: bool,
    /// In a set: each context root it reads (`event`, `nodes.<id>`) by the
    /// local that holds it (`roots.rs`).
    pub roots: Option<BTreeMap<String, String>>,
    /// Steps read under another name (`bind.rs`).
    pub steps: crate::bind::Bind,
    /// The deepest estimated Rhai depth allowed (`depth.rs`).
    pub limit: usize,
    /// Locals that hold a record as one local per field (`fields.rs`).
    records: Vec<fields::Record>,
    /// Locals, by position, that hold a record built by the set or blank.
    maps: Vec<usize>,
    /// In a set: its declared types (`crate::loops` stores a loop's names in them).
    pub types: Option<crate::typed::Types>,
}

impl<'a> Translator<'a> {
    pub fn new(mode: Mode, library: &'a [Function]) -> Self {
        Self {
            mode,
            library,
            locals: Vec::new(),
            temps: 0,
            used: BTreeSet::new(),
            modules: BTreeMap::new(),
            pure: false,
            let_types: true,
            roots: None,
            steps: crate::bind::Bind::default(),
            limit: depth::top_level(depth::ENGINE),
            records: Vec::new(),
            maps: Vec::new(),
            types: None,
        }
    }

    /// A platform or library function by name, in any case.
    pub fn function(&self, name: &str) -> Option<&'a Function> {
        let upper = name.to_ascii_uppercase();
        registry::find(&upper).or_else(|| self.library.iter().find(|f| f.name == upper))
    }

    /// Makes `name` a local; its Rhai variable.
    pub fn bind(&mut self, name: &str, col: usize) -> Result<String, Error> {
        if let Some(why) = crate::names::reserved(name) {
            return Err(Error::new(col, format!("`{name}` cannot be a name: {why}")));
        }
        let var = format!("v_{name}");
        self.locals
            .push((name.to_owned(), var.clone(), Ty::Any, false));
        Ok(var)
    }

    /// Gives the local `name` a static type (a typed name of a set).
    pub fn declare(&mut self, name: &str, ty: Ty, float: bool) {
        if let Some(local) = self.locals.iter_mut().rev().find(|l| l.0 == name) {
            (local.2, local.3) = (ty, float);
        }
    }

    /// Makes `name` another name of the Rhai variable `var`.
    pub fn alias(&mut self, name: &str, var: &str) {
        self.locals
            .push((name.to_owned(), var.to_owned(), Ty::Any, false));
    }

    /// Forgets the locals bound since there were `mark` of them.
    pub fn unbind(&mut self, mark: usize) {
        self.locals.truncate(mark);
        self.records.retain(|r| r.at < mark);
        self.maps.retain(|at| *at < mark);
    }

    pub fn mark(&self) -> usize {
        self.locals.len()
    }

    /// A fresh Rhai variable for intermediate values.
    pub fn temp(&mut self) -> String {
        self.temps += 1;
        format!("t_{}", self.temps)
    }

    pub fn expr(&mut self, e: &Expr) -> Result<Code, Error> {
        let mut float = false;
        let (rhai, ty, depth) = match &e.kind {
            Kind::Number(text) => {
                let rhai = number(text, e.col)?;
                float = rhai.contains('.');
                (rhai, Ty::Number, 1)
            }
            Kind::Text(text) => (string(text), Ty::Text, 1),
            Kind::Bool(b) => (b.to_string(), Ty::Boolean, 1),
            Kind::Path(segments) => {
                let (rhai, ty, is_float) = self.path(segments, e.col)?;
                float = is_float;
                (rhai, ty, segments.len())
            }
            Kind::Neg(x) => {
                let x = self.expr(x)?;
                self.expect(&x, Ty::Number, "`-`")?;
                let rhai = self.numeric("neg", &[&x.rhai]);
                (rhai, Ty::Number, x.depth + CALL)
            }
            Kind::Binary(op, a, b) => {
                let text = crate::operators::text_literal(a, b);
                let (a, b) = (self.expr(a)?, self.expr(b)?);
                let (rhai, ty, is_float) = self.binary(*op, (&a, &b), text, e.col)?;
                float = is_float;
                (rhai, ty, a.depth.max(b.depth) + CALL)
            }
            Kind::Call(name, args) => {
                let code = match crate::special::field(self, name, args) {
                    Some(code) => code?,
                    None => functions::call(self, name, args, e.col)?,
                };
                self.check(code.depth, e.col)?;
                return Ok(code);
            }
        };
        self.check(depth, e.col)?;
        let mut code = Code::new(rhai, ty, e.col, depth)?;
        code.float = float;
        Ok(code)
    }

    /// Refuses a translation deeper than the limit, at `col`.
    pub fn check(&self, depth: usize, col: usize) -> Result<(), Error> {
        depth::check(depth, self.limit, col)
    }

    /// `formula_<name>(args)`, with the mode's flags unless it is strict.
    pub fn numeric(&self, name: &str, args: &[&str]) -> String {
        let flags = self.mode.flags();
        let mut list = args.join(", ");
        if flags != 0 {
            let _ = write!(list, ", {flags}");
        }
        format!("formula_{name}({list})")
    }

    /// Fails when the type of `code` is known and is not `ty`; in loose
    /// mode numbers and booleans are read from any value.
    pub fn expect(&self, code: &Code, ty: Ty, what: &str) -> Result<(), Error> {
        let lenient = self.mode.loose() && matches!(ty, Ty::Number | Ty::Boolean);
        if code.ty == ty || code.ty == Ty::Any || ty == Ty::Any || lenient {
            return Ok(());
        }
        Err(Error::new(
            code.col,
            format!("{what} needs {}, got {}", wanted(ty), code.ty.name()),
        ))
    }

    /// Fails when both types are known and differ (strict mode).
    pub fn comparable(&self, a: &Code, b: &Code, what: &str, col: usize) -> Result<(), Error> {
        if a.ty == b.ty || a.ty == Ty::Any || b.ty == Ty::Any || self.mode.loose() {
            return Ok(());
        }
        Err(Error::new(
            col,
            format!("{what} cannot compare {} with {}", a.ty.name(), b.ty.name()),
        ))
    }

    /// Rhai parses the first brace of "if { let ... }" as the branch.
    /// Only guards need parentheses around an inlined predicate block.
    pub(crate) fn guard(&self, code: &Code, what: &str) -> Result<Code, Error> {
        let test = self.boolean(code, what)?;
        if test.rhai.starts_with('{') {
            let wrapped = format!("({})", test.rhai);
            return Code::new(wrapped, Ty::Boolean, test.col, test.depth + 1);
        }
        Ok(test)
    }

    /// The Rhai boolean of `code`, checked (or, loose, read) at run time
    /// when its type is unknown.
    pub fn boolean(&self, code: &Code, what: &str) -> Result<Code, Error> {
        self.expect(code, Ty::Boolean, what)?;
        if code.ty == Ty::Boolean {
            return Code::new(code.rhai.clone(), Ty::Boolean, code.col, code.depth);
        }
        // `to_truth` of a float is `x != 0` (NaN is TRUE, as `!=` has it).
        let rhai = if self.mode.loose() && code.float {
            format!("({} != 0.0)", code.rhai)
        } else if self.mode.loose() {
            format!("to_truth({})", code.rhai)
        } else {
            format!("formula_bool({}, {})", code.rhai, string(what))
        };
        Code::new(rhai, Ty::Boolean, code.col, code.depth + CALL)
    }

    /// `event.a.b`, `meta.a`, `nodes.id.a`, a local `x.a`, or `id.a` for
    /// `nodes.id.a`. Fields after the root are read with `?[…]`: a missing
    /// one is blank (`()`). A node stays `nodes.<id>` so the engine checks
    /// it is a dependency.
    fn path(&mut self, segments: &[String], col: usize) -> Result<(String, Ty, bool), Error> {
        let found = self.locals.iter().rposition(|l| l.0 == segments[0]);
        if let Some(field) = found.and_then(|at| self.field(at, segments)) {
            return Ok(field);
        }
        let local = found.map(|at| &self.locals[at]);
        if let (Some((_, var, ty, float)), 1) = (local, segments.len()) {
            return Ok((var.clone(), *ty, *float));
        }
        let (root, fields) = match (local, segments[0].as_str()) {
            (Some((_, var, ..)), _) => (var.clone(), &segments[1..]),
            (None, _) if self.pure => {
                let message = format!("`{}` is no parameter of the function", segments[0]);
                return Err(Error::new(col, message));
            }
            (None, "event" | "meta") => (segments[0].clone(), &segments[1..]),
            (None, "nodes") => match segments.get(1) {
                Some(id) => (self.steps.node(id), &segments[2..]),
                None => return Err(Error::new(col, "`nodes` needs a node id: nodes.<id>")),
            },
            (None, id) => (self.steps.node(id), &segments[1..]),
        };
        let root = crate::roots::local(self, root);
        let rhai = fields.iter().fold(root, |mut code, field| {
            let _ = write!(code, "?[\"{field}\"]");
            code
        });
        Ok((rhai, Ty::Any, false))
    }
}
