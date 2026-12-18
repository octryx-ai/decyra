//! Branch destinations are forward offsets into private, immutable code.
use super::{Action, Instruction, Layout, Root, V};
use crate::{
    bind::Bind,
    parser::{Expr, Kind},
};

pub(super) struct Compiler<'a> {
    pub layout: &'a Layout,
    linker: &'a super::library::Linker<'a>,
    mode: super::Mode,
    pub bind: Bind,
    pub code: Vec<Instruction>,
    pub entry: usize,
    max_depth: usize,
    pub(super) bindings: Vec<String>,
}

impl<'a> Compiler<'a> {
    pub fn new(
        layout: &'a Layout,
        config: &crate::config::FormulaConfig,
        linker: &'a super::library::Linker<'a>,
        mode: super::Mode,
    ) -> Result<Self, String> {
        Ok(Self {
            layout,
            linker,
            mode,
            bind: Bind::new(&config.bind)?.optional(&config.bind_optional),
            code: Vec::new(),
            entry: 0,
            bindings: Vec::new(),
            max_depth: config.max_expr_depth.unwrap_or(128),
        })
    }

    pub fn emit(&mut self, column: usize, action: Action) {
        self.code.push(Instruction {
            entry: self.entry,
            column,
            action,
        });
    }

    pub fn expression(&mut self, e: &Expr, depth: usize) -> Result<(), String> {
        if depth > self.max_depth || self.code.len() >= 1_000_000 {
            return Err(format!("column {}: native compiler limit exceeded", e.col));
        }
        let next = depth + 1;
        let action = match &e.kind {
            Kind::Bool(b) => Action::Constant(V::Bool(*b)),
            Kind::Text(s) => Action::Constant(V::from(s.as_str())),
            Kind::Number(s) => Action::Constant(
                number(s).ok_or_else(|| format!("column {}: invalid number", e.col))?,
            ),
            Kind::Path(parts) => self.path(parts)?,
            Kind::Neg(a) => {
                self.expression(a, next)?;
                Action::Negate
            }
            Kind::Binary(op, a, b) => {
                self.expression(a, next)?;
                self.expression(b, next)?;
                Action::Binary(*op)
            }
            Kind::Call(name, args) => return self.call(name, args, e.col, next),
        };
        self.emit(e.col, action);
        Ok(())
    }

    fn path(&mut self, parts: &[String]) -> Result<Action, String> {
        let (head, tail) = parts.split_first().ok_or("empty path")?;
        let (root, fields) = if let Some(root) = self.bound(head) {
            (root, tail)
        } else if let Some(slot) = self.layout.slot(head) {
            (Root::Local(slot), tail)
        } else {
            if self.linker.inside() {
                return Err(format!("unknown function variable '{head}'"));
            }
            match head.as_str() {
                "event" => (Root::Event, tail),
                "meta" => (Root::Meta, tail),
                "nodes" => {
                    let (id, fields) = tail.split_first().ok_or("nodes needs a step")?;
                    (self.node(id), fields)
                }
                _ => (self.node(head), tail),
            }
        };
        Ok(Action::Read(root, fields.to_vec()))
    }

    fn node(&mut self, name: &str) -> Root {
        let path = self.bind.node(name);
        Root::Node(path.trim_start_matches("nodes.").to_owned())
    }

    fn branch(
        &mut self,
        [test, yes, no]: [&Expr; 3],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        self.expression(test, depth)?;
        let branch = self.code.len();
        self.emit(col, Action::Unless(0));
        self.expression(yes, depth)?;
        let end = self.code.len();
        self.emit(col, Action::Jump(0));
        self.code[branch].action = Action::Unless(self.code.len());
        self.expression(no, depth)?;
        self.code[end].action = Action::Jump(self.code.len());
        Ok(())
    }
    fn logical(
        &mut self,
        op: &str,
        first: &Expr,
        rest: &[Expr],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        self.expression(first, depth)?;
        let mut jumps = Vec::new();
        for arg in rest {
            jumps.push(self.code.len());
            self.emit(col, Action::ShortCircuit(op == "OR", 0));
            self.expression(arg, depth)?;
        }
        self.emit(col, Action::Truth);
        for offset in jumps {
            self.code[offset].action = Action::ShortCircuit(op == "OR", self.code.len());
        }
        Ok(())
    }
    fn block(&mut self, key: &Expr, value: &Expr, col: usize, depth: usize) -> Result<(), String> {
        let Kind::Text(name) = &key.kind else {
            return Err("BLOCK requires a literal name".into());
        };
        let callback = self
            .linker
            .blocks
            .get(name)
            .ok_or_else(|| format!("column {col}: unknown block '{name}'"))?
            .clone();
        self.expression(value, depth)?;
        self.emit(col, Action::Block(name.clone(), callback));
        Ok(())
    }
    fn regular(
        &mut self,
        name: &str,
        args: &[Expr],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        match (name, args) {
            ("TYPED__", [key, value]) => {
                let Kind::Text(key) = &key.kind else {
                    return Err("expected a loop variable".into());
                };
                self.expression(value, depth)?;
                if let Some(slot) = self.layout.slot(key) {
                    self.emit(col, Action::Coerce(slot));
                }
            }
            ("INITIAL__", [key]) => {
                let Kind::Text(key) = &key.kind else {
                    return Err("expected a loop variable".into());
                };
                self.emit(
                    col,
                    self.layout
                        .slot(key)
                        .map_or(Action::Constant(V::Blank), Action::Initial),
                );
            }
            _ => {
                let function =
                    super::calls::resolve(name, args).map_err(|e| format!("column {col}: {e}"))?;
                for arg in args {
                    self.expression(arg, depth)?;
                }
                self.emit(col, Action::Call(function, args.len()));
            }
        }
        Ok(())
    }
    fn call(&mut self, name: &str, args: &[Expr], col: usize, depth: usize) -> Result<(), String> {
        let upper = name.to_ascii_uppercase();
        if let Some(body) = self.linker.resolve(&upper, args.len(), self.mode)? {
            for arg in args {
                self.expression(arg, depth)?;
            }
            self.emit(col, Action::Library(body, args.len()));
            return Ok(());
        }
        if upper == "RECORD" && args.len() > 64 {
            super::calls::resolve(name, args)?;
            self.emit(
                col,
                Action::Constant(V::Record(decyra_values::native::Record::default())),
            );
            for (i, [key, value]) in args.as_chunks::<2>().0.iter().enumerate() {
                let Kind::Text(key) = &key.kind else {
                    return Err("expected a literal key".into());
                };
                self.expression(value, depth)?;
                self.emit(col, Action::Put(key.clone(), (i + 1) * 2 == args.len()));
            }
            return Ok(());
        }
        self.builtin(&upper, name, args, col, depth)
    }
    fn builtin(
        &mut self,
        upper: &str,
        name: &str,
        args: &[Expr],
        col: usize,
        depth: usize,
    ) -> Result<(), String> {
        match (upper, args) {
            (op @ ("MAP" | "FILTER" | "REDUCE" | "SCAN" | "@ALL" | "@EXISTS"), _) => {
                self.iteration(op, args, col, depth)?;
            }
            ("IF", [test, yes, no]) => {
                self.branch([test, yes, no], col, depth)?;
            }
            (op @ ("AND" | "OR"), [first, rest @ ..]) => {
                self.logical(op, first, rest, col, depth)?;
            }
            ("LET", [_, _, _, ..]) => self.locals(args, col, depth)?,
            ("IFS", [_, _, ..]) => self.choices(None, args, col, depth)?,
            ("SWITCH", [subject, rest @ ..]) if rest.len() >= 2 => {
                self.choices(Some(subject), rest, col, depth)?;
            }
            ("IFERROR", [value, fallback]) => self.recover(value, fallback, col, depth)?,
            ("BLANK", []) => self.emit(col, Action::Constant(V::Blank)),
            ("NOW", []) => self.emit(col, Action::Read(Root::Meta, vec!["now".into()])),
            (op @ ("NOT" | "ISBLANK"), [value]) => {
                self.expression(value, depth)?;
                let action = if op == "NOT" {
                    Action::Not
                } else {
                    Action::IsBlank
                };
                self.emit(col, action);
            }
            ("BLOCK", [key, value]) => {
                self.block(key, value, col, depth)?;
            }
            _ => self.regular(name, args, col, depth)?,
        }
        Ok(())
    }
}

fn number(text: &str) -> Option<V> {
    text.parse().map(V::Int).ok().or_else(|| {
        text.parse::<f64>()
            .ok()
            .filter(|x| x.is_finite())
            .map(V::Float)
    })
}
