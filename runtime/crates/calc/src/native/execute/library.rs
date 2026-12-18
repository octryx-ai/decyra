use super::{Fault, Frame, V};
use crate::native::library::Body;
use decyra_values::native::Record;

impl Frame<'_> {
    pub(super) fn library(&mut self, body: &Body, n: usize) -> Result<V, Fault> {
        let at = self
            .stack
            .len()
            .checked_sub(n)
            .ok_or("missing library arguments")?;
        let args = self.stack.split_off(at);
        let value = |i: usize| args.get(i).cloned().unwrap_or(V::Blank);
        match body {
            Body::Model(_, call, names) => {
                let mut input = Record::default();
                for (i, name) in names.iter().enumerate() {
                    input.set(name, value(i));
                }
                Ok(call(&V::Record(input.sorted()))?)
            }
            Body::Formula(program, params) => {
                if self.depth >= crate::native::library::MAX_DEPTH {
                    return Err(Fault::Limit("library depth"));
                }
                let mut child = self.child(program);
                for (i, slot) in params.iter().enumerate() {
                    child.slots.set(*slot, value(i))?;
                }
                child.evaluate(&program.code)?;
                child.result(program.outputs.as_deref())
            }
        }
    }
    fn child(&self, program: &super::Program) -> Frame<'_> {
        Frame {
            inputs: Vec::new(),
            deadline: self.deadline,
            depth: self.depth + 1,
            remaining: self.remaining,
            source: self.source,
            meta: self.meta.clone(),
            slots: program.layout.start(),
            stack: Vec::new(),
            bindings: Vec::new(),
            handlers: Vec::new(),
            loops: Vec::new(),
            mode: program.mode,
            limits: self.limits,
            pc: 0,
        }
    }
    fn result(&mut self, outputs: Option<&[(String, usize)]>) -> Result<V, Fault> {
        let Some(outputs) = outputs else {
            return Ok(self.pop()?);
        };
        let mut record = Record::default();
        for (name, slot) in outputs {
            let v = self.slots.get(*slot).ok_or("missing result")?;
            if outputs.len() == 1 {
                return Ok(v.clone());
            }
            if !matches!(v, V::Blank) {
                record.set(name, v.clone());
            }
        }
        Ok(V::Record(record.sorted()))
    }
}
