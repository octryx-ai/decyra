//! Temporary bindings are scoped to one expression and never enter the output layout.
use super::{Action, Root, compiler::Compiler};
use crate::parser::{Expr, Kind};

impl Compiler<'_> {
    pub(super) fn locals(&mut self, args: &[Expr], col: usize, depth: usize) -> Result<(), String> {
        let (pairs, tail) = args.as_chunks::<2>();
        let [result] = tail else {
            return Err("LET requires pairs followed by a result".into());
        };
        let base = self.bindings.len();
        for [name, value] in pairs {
            let Kind::Path(path) = &name.kind else {
                return Err("LET requires a name".into());
            };
            let [key] = path.as_slice() else {
                return Err("LET requires a single name".into());
            };
            if let Some(why) = crate::names::reserved(key) {
                return Err(format!("{key}: {why}"));
            }
            self.expression(value, depth)?;
            self.emit(name.col, Action::Save);
            self.bindings.push(key.clone());
        }
        self.expression(result, depth)?;
        self.bindings.truncate(base);
        self.emit(col, Action::Release(base));
        Ok(())
    }

    pub(super) fn choices(
        &mut self,
        subject: Option<&Expr>,
        args: &[Expr],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        let base = self.bindings.len();
        if let Some(value) = subject {
            self.expression(value, depth)?;
            self.emit(col, Action::Save);
            self.bindings.push(String::new());
        }
        let (cases, other) = args.as_chunks::<2>();
        let mut exits = Vec::new();
        for [test, result] in cases {
            self.expression(test, depth)?;
            if subject.is_some() {
                self.emit(test.col, Action::Matches(base));
            }
            let branch = self.code.len();
            self.emit(test.col, Action::Unless(0));
            self.expression(result, depth)?;
            exits.push(self.code.len());
            self.emit(col, Action::Jump(0));
            self.code[branch].action = Action::Unless(self.code.len());
        }
        if let [fallback] = other {
            self.expression(fallback, depth)?;
        } else {
            self.emit(col, Action::NoMatch);
        }
        for exit in exits {
            self.code[exit].action = Action::Jump(self.code.len());
        }
        if subject.is_some() {
            self.bindings.truncate(base);
            self.emit(col, Action::Release(base));
        }
        Ok(())
    }

    pub(super) fn recover(
        &mut self,
        value: &Expr,
        fallback: &Expr,
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        let start = self.code.len();
        self.emit(col, Action::Try(0));
        self.expression(value, depth)?;
        let end = self.code.len();
        self.emit(col, Action::Commit(0));
        self.code[start].action = Action::Try(self.code.len());
        self.expression(fallback, depth)?;
        self.code[end].action = Action::Commit(self.code.len());
        Ok(())
    }

    pub(super) fn bound(&self, name: &str) -> Option<Root> {
        self.bindings
            .iter()
            .rposition(|n| n == name)
            .map(Root::Binding)
    }
}
