//! Signed packages contain instructions and numbered slots. Host callbacks are linked on load.
use super::{
    Action, Instruction, Layout, Mode, Op, Program, Project, Root, V, calls,
    execute::iteration::KindOfLoop, library::Body,
};
use crate::typed::TypeDef;
use decyra_values::native::SlotType;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    version: u8,
    slots: Vec<Option<TypeDef>>,
    mode: Mode,
    outputs: Option<Vec<(String, usize)>>,
    keep_blank: bool,
    code: Vec<(usize, usize, Wire)>,
}
#[derive(Serialize, Deserialize)]
enum Function {
    Model(String, Vec<String>),
    Formula(Box<Image>, Vec<usize>),
}
#[derive(Serialize, Deserialize)]
enum Wire {
    Constant(Value),
    Block(String),
    Library(Function, usize),
    Call(String, usize),
    Put(String, bool),
    Initial(usize),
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
    Begin(KindOfLoop, usize),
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
impl Program {
    pub fn encode(&self) -> Result<String, String> {
        let mut budget = 1_000_000;
        let image = self.image(&mut budget)?;
        serde_json::to_string(&image).map_err(|e| e.to_string())
    }
    fn image(&self, budget: &mut usize) -> Result<Image, String> {
        *budget = budget
            .checked_sub(self.code.len())
            .ok_or("package instruction limit")?;
        let code = self
            .code
            .iter()
            .map(|i| Ok((i.entry, i.column, i.action.wire(budget)?)))
            .collect::<Result<_, String>>()?;
        Ok(Image {
            version: 2,
            code,
            slots: self.schema.clone(),
            mode: self.mode,
            outputs: self.outputs.clone(),
            keep_blank: self.keep_blank,
        })
    }
}
impl Action {
    fn wire(&self, budget: &mut usize) -> Result<Wire, String> {
        Ok(match self {
            Action::Constant(v) => Wire::Constant(v.to_json()),
            Action::Block(name, _) => Wire::Block(name.clone()),
            Action::Call(f, n) => Wire::Call(f.name.into(), *n),
            Action::Library(body, n) => Wire::Library(
                match body.as_ref() {
                    Body::Model(name, _, names) => Function::Model(name.clone(), names.clone()),
                    Body::Formula(program, slots) => {
                        Function::Formula(Box::new(program.image(budget)?), slots.clone())
                    }
                },
                *n,
            ),
            Action::Put(a, b) => Wire::Put(a.clone(), *b),
            Action::Initial(a) => Wire::Initial(*a),
            Action::Read(a, b) => Wire::Read(a.clone(), b.clone()),
            Action::Store(a) => Wire::Store(*a),
            Action::Coerce(a) => Wire::Coerce(*a),
            Action::Binary(a) => Wire::Binary(*a),
            Action::Negate => Wire::Negate,
            Action::IsBlank => Wire::IsBlank,
            Action::Truth => Wire::Truth,
            Action::Not => Wire::Not,
            Action::Jump(a) => Wire::Jump(*a),
            Action::Unless(a) => Wire::Unless(*a),
            Action::ShortCircuit(a, b) => Wire::ShortCircuit(*a, *b),
            Action::Begin(a, b) => Wire::Begin(*a, *b),
            Action::Yield => Wire::Yield,
            Action::Next(a, b) => Wire::Next(*a, *b),
            Action::Save => Wire::Save,
            Action::Release(a) => Wire::Release(*a),
            Action::Matches(a) => Wire::Matches(*a),
            Action::NoMatch => Wire::NoMatch,
            Action::Try(a) => Wire::Try(*a),
            Action::Commit(a) => Wire::Commit(*a),
            Action::StopIf => Wire::StopIf,
        })
    }
}
impl Project {
    pub fn decode(&self, text: &str) -> Result<Program, String> {
        let image: Image =
            serde_json::from_str(text).map_err(|e| format!("invalid native program: {e}"))?;
        image.link(self, 0)
    }
    fn resolve_block(&self, name: &str) -> Result<super::Block, String> {
        self.blocks
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown package block '{name}'"))
    }
}
impl Image {
    fn layout(&self) -> Result<Layout, String> {
        let fields = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let name = format!("v_{}", i + 1);
                let kind = t
                    .as_ref()
                    .map_or(Ok(SlotType::Untyped), |t| t.slot(&name))?;
                Ok((name, kind))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if self
            .outputs
            .iter()
            .flatten()
            .any(|(_, i)| *i >= fields.len())
        {
            return Err("invalid output slot".into());
        }
        Layout::new(fields)
    }

    fn link(self, p: &Project, depth: usize) -> Result<Program, String> {
        if self.version != 2 || depth > super::library::MAX_DEPTH || self.code.len() > 1_000_000 {
            return Err("unsupported native program".into());
        }
        let layout = self.layout()?;
        let len = self.code.len();
        let code = self
            .code
            .into_iter()
            .enumerate()
            .map(|(pc, (entry, column, w))| {
                w.validate(pc, len, self.slots.len())?;
                Ok(Instruction {
                    entry,
                    column,
                    action: w.link(p, depth)?,
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Program {
            code,
            layout,
            schema: self.slots,
            mode: self.mode,
            outputs: self.outputs,
            keep_blank: self.keep_blank,
        })
    }
}
impl Function {
    fn link(self, p: &Project, depth: usize, n: usize) -> Result<Body, String> {
        match self {
            Self::Model(name, names) if n <= names.len() => {
                Ok(Body::Model(name.clone(), p.resolve_block(&name)?, names))
            }
            Self::Formula(image, slots)
                if n <= slots.len() && slots.iter().all(|i| *i < image.slots.len()) =>
            {
                Ok(Body::Formula(image.link(p, depth + 1)?, slots))
            }
            _ => Err("invalid library arguments".into()),
        }
    }
}
impl Wire {
    fn validate(&self, pc: usize, len: usize, slots: usize) -> Result<(), String> {
        let valid = match self {
            Self::Read(Root::Local(i), _) | Self::Store(i) | Self::Coerce(i) | Self::Initial(i) => {
                *i < slots
            }
            Self::Jump(i)
            | Self::Unless(i)
            | Self::ShortCircuit(_, i)
            | Self::Begin(_, i)
            | Self::Try(i)
            | Self::Commit(i) => *i > pc && *i <= len,
            Self::Next(i, _) => *i <= pc,
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err("invalid instruction operand".into())
        }
    }
    fn link(self, p: &Project, depth: usize) -> Result<Action, String> {
        Ok(match self {
            Wire::Constant(v) => Action::Constant(V::from(&v)),
            Wire::Block(name) => Action::Block(name.clone(), p.resolve_block(&name)?),
            Wire::Call(name, n) => {
                Action::Call(calls::lookup(&name, n).ok_or("unknown native function")?, n)
            }
            Wire::Library(f, n) => Action::Library(Arc::new(f.link(p, depth, n)?), n),
            Wire::Put(a, b) => Action::Put(a, b),
            Wire::Initial(a) => Action::Initial(a),
            Wire::Read(a, b) => Action::Read(a, b),
            Wire::Store(a) => Action::Store(a),
            Wire::Coerce(a) => Action::Coerce(a),
            Wire::Binary(a) => Action::Binary(a),
            Wire::Negate => Action::Negate,
            Wire::IsBlank => Action::IsBlank,
            Wire::Truth => Action::Truth,
            Wire::Not => Action::Not,
            Wire::Jump(a) => Action::Jump(a),
            Wire::Unless(a) => Action::Unless(a),
            Wire::ShortCircuit(a, b) => Action::ShortCircuit(a, b),
            Wire::Begin(a, b) => Action::Begin(a, b),
            Wire::Yield => Action::Yield,
            Wire::Next(a, b) => Action::Next(a, b),
            Wire::Save => Action::Save,
            Wire::Release(a) => Action::Release(a),
            Wire::Matches(a) => Action::Matches(a),
            Wire::NoMatch => Action::NoMatch,
            Wire::Try(a) => Action::Try(a),
            Wire::Commit(a) => Action::Commit(a),
            Wire::StopIf => Action::StopIf,
        })
    }
}
