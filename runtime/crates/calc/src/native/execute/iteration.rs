//! A cursor advances one item per pass and shares the frame's instruction budget.
use super::{Fault, Frame, V};
use crate::{
    native::{Action, compiler::Compiler, operators},
    parser::{Expr, Kind},
};

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::native) enum KindOfLoop {
    Map,
    All,
    Exists,
    Filter,
    Reduce,
    Scan,
}

use KindOfLoop::{All, Exists, Filter, Map, Reduce, Scan};

pub(super) struct Cursor {
    kind: KindOfLoop,
    source: V,
    at: usize,
    base: usize,
    accumulator: V,
    output: Vec<V>,
}

impl Compiler<'_> {
    pub(in crate::native) fn iteration(
        &mut self,
        name: &str,
        args: &[Expr],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        let kind = match name {
            "@ALL" => All,
            "@EXISTS" => Exists,
            "MAP" => Map,
            "FILTER" => Filter,
            "REDUCE" => Reduce,
            _ => Scan,
        };
        let fold = matches!(kind, Reduce | Scan);
        let n = if fold { 2 } else { 1 };
        if args.len() != n + 1 && !(fold && args.len() == 4) {
            return Err(format!("{name}: invalid argument count"));
        }
        for input in &args[..n] {
            self.expression(input, depth)?;
        }
        let start = self.code.len();
        self.emit(col, Action::Begin(kind, 0));
        self.lambda(&args[n], n, depth)?;
        self.emit(col, Action::Yield);
        if let Some(stop) = args.get(n + 1) {
            self.lambda(stop, 1, depth)?;
        }
        self.emit(col, Action::Next(start + 1, args.len() == 4));
        self.code[start].action = Action::Begin(kind, self.code.len());
        Ok(())
    }

    fn lambda(&mut self, expr: &Expr, n: usize, depth: usize) -> Result<(), String> {
        let Kind::Call(name, args) = &expr.kind else {
            return Err("expected LAMBDA".into());
        };
        if !name.eq_ignore_ascii_case("LAMBDA") || args.len() != n + 1 {
            return Err(format!("expected LAMBDA with {n} parameters"));
        }
        let base = self.bindings.len();
        for arg in &args[..n] {
            let Kind::Path(path) = &arg.kind else {
                return Err("expected lambda parameter".into());
            };
            let [key] = path.as_slice() else {
                return Err("expected a single name".into());
            };
            if let Some(why) = crate::names::reserved(key) {
                return Err(format!("{key}: {why}"));
            }
            self.bindings.push(key.clone());
        }
        self.expression(&args[n], depth)?;
        self.bindings.truncate(base);
        Ok(())
    }
}

impl Frame<'_> {
    pub(super) fn begin(&mut self, kind: KindOfLoop, end: usize) -> Result<(), Fault> {
        let source = self.pop()?;
        let accumulator = if matches!(kind, Reduce | Scan) {
            self.pop()?
        } else {
            V::Blank
        };
        let base = self.bindings.len();
        self.loops.push(Cursor {
            kind,
            source,
            at: 0,
            base,
            accumulator,
            output: Vec::new(),
        });
        let start = self.pc;
        self.pc = end;
        self.advance(start, false)
    }

    pub(super) fn collect_item(&mut self) -> Result<(), Fault> {
        let result = self.pop()?;
        let cursor = self.loops.last_mut().ok_or("missing loop")?;
        match cursor.kind {
            All | Exists => {
                let hit = operators::truth(&result, self.mode)?;
                if hit == (cursor.kind == Exists) {
                    cursor.accumulator = V::Bool(hit);
                }
            }
            Map => cursor.output.push(result),
            Filter => {
                if operators::truth(&result, self.mode)? {
                    cursor.output.push(self.bindings[cursor.base].clone());
                }
            }
            Reduce | Scan => {
                if cursor.kind == Scan {
                    cursor.output.push(result.clone());
                }
                self.bindings[cursor.base] = result.clone();
                cursor.accumulator = result;
            }
        }
        Ok(())
    }

    pub(super) fn advance(&mut self, start: usize, stop: bool) -> Result<(), Fault> {
        let cursor = self.loops.last_mut().ok_or("missing loop")?;
        self.bindings.truncate(cursor.base);
        let decided =
            matches!(cursor.kind, All | Exists) && matches!(cursor.accumulator, V::Bool(_));
        if !stop
            && !decided
            && let Some(item) = cursor.next()?
        {
            if matches!(cursor.kind, Reduce | Scan) {
                self.bindings.push(cursor.accumulator.clone());
            }
            self.bindings.push(item);
            if self.bindings.len() > self.limits.stack {
                return Err(Fault::Limit("binding"));
            }
            self.pc = start;
            return Ok(());
        }
        let done = self.loops.pop().ok_or("missing loop")?;
        self.push(match done.kind {
            Reduce => done.accumulator,
            All | Exists => {
                if matches!(done.accumulator, V::Blank) {
                    V::Bool(done.kind == All)
                } else {
                    done.accumulator
                }
            }
            _ => V::List(done.output.into()),
        })
    }
}

impl Cursor {
    fn next(&mut self) -> Result<Option<V>, Fault> {
        let index = self.at;
        self.at += 1;
        Ok(match &self.source {
            V::Blank => None,
            V::List(items) => items.get(index).cloned(),
            V::Matrix(m) => m.record(index + 1).map(V::Record),
            _ => return Err("expected a list or matrix".into()),
        })
    }
}
