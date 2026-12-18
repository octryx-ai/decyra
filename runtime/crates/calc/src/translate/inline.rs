//! A library function written as a formula, inlined at the call site: its
//! body is translated there, each parameter a fresh local that holds its
//! argument (computed once, before the body) or the literal itself. The
//! body sees only its parameters and keeps the function's mode (its own,
//! or the caller's with `callerMode`, as in its Rhai function), and the
//! type of each argument, so its operators and the result are typed. A body that reaches itself through other
//! library formulas, or that has more than [`MAX_NODES`] nodes with the
//! library formulas it inlines in turn, stays a call; so does a body whose
//! translation fails here (its Rhai function then reports the error).

use std::fmt::Write as _;

use super::{BLOCK, Code, Translator};
use crate::lexer::Error;
use crate::mode::Mode;
use crate::parser::{self, Expr, Kind};
use crate::registry::{Arity, Function, Impl, Ty};

/// Most nodes of an inlined body, counting the bodies of the library
/// formulas it inlines in turn; a larger one stays a call.
pub const MAX_NODES: usize = 64;

/// A parameter of the body: name, Rhai, static type, always a float.
type Param = (String, String, Ty, bool);

impl Translator<'_> {
    /// The inlined call of `f` on `args` (translated as `codes`), or
    /// `None` when `f` stays a call.
    pub fn inline(
        &mut self,
        f: &Function,
        args: &[Expr],
        codes: &[Code],
        col: usize,
    ) -> Option<Code> {
        let Impl::Formula(text) = &f.implementation else {
            return None;
        };
        if crate::coverage::on() && !f.tests.is_empty() {
            return None; // counted in its definition
        }
        expanded(self.library, f)?;
        let body = parser::parse(text).ok()?;
        let plain = !binds(&body);
        let (prelude, params) = self.arguments(f, args, codes, plain);
        let mode = f.mode.unwrap_or(self.mode);
        let code = (self.body(&body, &params, mode, true).ok())
            .or_else(|| self.body(&body, &params, mode, false).ok())?;
        let ty = if f.returns == Ty::Any {
            code.ty
        } else {
            f.returns
        };
        let float = code.float && ty == Ty::Number;
        let (rhai, depth) = if prelude.is_empty() {
            (code.rhai, code.depth)
        } else {
            let depth = super::deepest(codes).max(code.depth) + BLOCK;
            (format!("{{ {prelude}{} }}", code.rhai), depth)
        };
        self.check(depth, col).ok()?;
        let mut out = Code::new(rhai, ty, col, depth).ok()?;
        out.float = float;
        Some(out)
    }

    /// The `let` statements for the arguments that are not literals (nor,
    /// when the body binds no names that could hide them, variables), and
    /// what each parameter reads.
    fn arguments(
        &mut self,
        f: &Function,
        args: &[Expr],
        codes: &[Code],
        plain: bool,
    ) -> (String, Vec<Param>) {
        let mut prelude = String::new();
        let mut params = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            let param = match (codes.get(i), &p.arity) {
                (Some(code), _) if literal(&args[i]) || plain && variable(&code.rhai) => {
                    (code.rhai.clone(), code.ty, code.float)
                }
                (Some(code), _) => {
                    let t = self.temp();
                    let _ = write!(prelude, "let {t} = {}; ", code.rhai);
                    (t, code.ty, code.float)
                }
                (None, Arity::Optional(default)) => (default.clone(), Ty::Any, false),
                (None, _) => break,
            };
            params.push((p.name.clone(), param.0, param.1, param.2));
        }
        (prelude, params)
    }

    /// The body with only `params` bound, in `mode`; with the arguments'
    /// types when `typed`.
    fn body(
        &mut self,
        body: &Expr,
        params: &[Param],
        mode: Mode,
        typed: bool,
    ) -> Result<Code, Error> {
        let locals = std::mem::take(&mut self.locals);
        let records = std::mem::take(&mut self.records);
        let maps = std::mem::take(&mut self.maps);
        let (outer, pure) = (self.mode, self.pure);
        (self.mode, self.pure) = (mode, true);
        let code = self
            .bind_params(params, typed)
            .and_then(|()| self.expr(body));
        (self.locals, self.records, self.maps) = (locals, records, maps);
        (self.mode, self.pure) = (outer, pure);
        code
    }

    fn bind_params(&mut self, params: &[Param], typed: bool) -> Result<(), Error> {
        for (name, rhai, ty, float) in params {
            self.bind(name, 1)?;
            if let Some(local) = self.locals.last_mut() {
                rhai.clone_into(&mut local.1);
            }
            if typed {
                self.declare(name, *ty, *float);
            }
        }
        Ok(())
    }
}

fn literal(e: &Expr) -> bool {
    matches!(e.kind, Kind::Number(_) | Kind::Text(_) | Kind::Bool(_))
}

/// A Rhai variable: reading it has no cost and cannot fail.
fn variable(rhai: &str) -> bool {
    rhai.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && rhai.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether the body binds names (`LET`, `LAMBDA`): a variable given as an
/// argument could be hidden by one of them.
fn binds(body: &Expr) -> bool {
    let mut stack = vec![body];
    while let Some(e) = stack.pop() {
        match &e.kind {
            Kind::Neg(x) => stack.push(x),
            Kind::Binary(_, a, b) => stack.extend([&**a, &**b]),
            Kind::Call(name, _)
                if ["LET", "LAMBDA"]
                    .iter()
                    .any(|b| name.eq_ignore_ascii_case(b)) =>
            {
                return true;
            }
            Kind::Call(_, args) => stack.extend(args),
            _ => {}
        }
    }
    false
}

/// The nodes and the library formulas it calls of a formula body; `None`
/// when it does not parse.
fn walk<'f>(library: &'f [Function], text: &str) -> Option<(usize, Vec<&'f Function>)> {
    let body = parser::parse(text).ok()?;
    let (mut nodes, mut calls) = (0, Vec::new());
    let mut stack = vec![&body];
    while let Some(e) = stack.pop() {
        nodes += 1;
        match &e.kind {
            Kind::Neg(x) => stack.push(x),
            Kind::Binary(_, a, b) => stack.extend([&**a, &**b]),
            Kind::Call(name, args) => {
                let upper = name.to_ascii_uppercase();
                let called = library.iter().find(|g| g.name == upper);
                calls.extend(called.filter(|g| matches!(g.implementation, Impl::Formula(_))));
                stack.extend(args);
            }
            _ => {}
        }
    }
    Some((nodes, calls))
}

fn body_of(f: &Function) -> &str {
    match &f.implementation {
        Impl::Formula(text) => text,
        _ => "",
    }
}

/// Whether `f`'s body reaches `f` again through library formulas.
fn recursive(library: &[Function], f: &Function) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    let mut todo = vec![f];
    while let Some(g) = todo.pop() {
        let Some((_, calls)) = walk(library, body_of(g)) else {
            continue;
        };
        for h in calls {
            if h.name == f.name {
                return true;
            }
            if !seen.contains(&h.name.as_str()) {
                seen.push(&h.name);
                todo.push(h);
            }
        }
    }
    false
}

/// The nodes of `f`'s body with the library formulas it inlines in turn
/// (a call that stays a call is one node); `None` when `f` stays a call.
fn expanded(library: &[Function], f: &Function) -> Option<usize> {
    if recursive(library, f) {
        return None;
    }
    let (mut nodes, calls) = walk(library, body_of(f))?;
    for g in calls {
        nodes += expanded(library, g)
            .filter(|n| *n <= MAX_NODES)
            .unwrap_or(1)
            - 1;
        if nodes > MAX_NODES {
            return None;
        }
    }
    (nodes <= MAX_NODES).then_some(nodes)
}
