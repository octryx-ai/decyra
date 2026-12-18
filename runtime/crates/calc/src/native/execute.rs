//! Every run owns its stack and variables. Errors discard the entire frame.
pub(super) mod iteration;
mod library;
use super::{Action, Fault, Limits, Mode, Program, Root, V, operators};
use decyra_values::native::Variables;
use serde_json::{Map, Value};
use std::cell::Cell;

#[derive(Clone, Copy)]
enum Source<'a> {
    Json(&'a Value, &'a Map<String, Value>),
    Native(&'a V, &'a decyra_values::native::Record),
}

struct Frame<'a> {
    deadline: Option<std::time::Instant>,
    depth: usize,
    remaining: &'a Cell<usize>,
    inputs: Vec<(&'a Value, V)>,
    source: Source<'a>,
    meta: V,
    slots: Variables,
    stack: Vec<V>,
    bindings: Vec<V>,
    handlers: Vec<Handler>,
    loops: Vec<iteration::Cursor>,
    mode: Mode,
    limits: Limits,
    pc: usize,
}

struct Handler {
    resume: usize,
    loops: usize,
    stack: usize,
    bindings: usize,
}
mod run;
impl Frame<'_> {
    fn evaluate(&mut self, code: &[super::Instruction]) -> Result<(), Fault> {
        while let Some(ins) = code.get(self.pc) {
            if self.pc.is_multiple_of(64)
                && self
                    .deadline
                    .is_some_and(|d| std::time::Instant::now() >= d)
            {
                return Err(Fault::Limit("deadline"));
            }
            self.remaining.set(
                self.remaining
                    .get()
                    .checked_sub(1)
                    .ok_or(Fault::Limit("instruction"))?,
            );
            self.pc += 1;
            match self.execute(&ins.action) {
                Ok(true) => break,
                Ok(false) => {}
                Err(limit @ Fault::Limit(_)) => return Err(limit),
                Err(Fault::Formula(message)) => {
                    let Some(handler) = self.handlers.pop() else {
                        return Err(format!(
                            "entry {}, column {}: {message}",
                            ins.entry, ins.column
                        )
                        .into());
                    };
                    self.loops.truncate(handler.loops);
                    self.stack.truncate(handler.stack);
                    self.bindings.truncate(handler.bindings);
                    self.pc = handler.resume;
                }
            }
        }
        Ok(())
    }
    fn pop(&mut self) -> Result<V, String> {
        self.stack.pop().ok_or_else(|| "empty operand stack".into())
    }

    fn test(&mut self) -> Result<bool, String> {
        operators::truth(&self.pop()?, self.mode)
    }

    fn read(&mut self, root: &Root, path: &[String]) -> Result<V, String> {
        let mut value = match root {
            Root::Binding(i) => self.bindings.get(*i).ok_or("missing binding")?,
            Root::Local(slot) => self.slots.get(*slot).ok_or("missing slot")?,
            Root::Meta => &self.meta,
            Root::Event => match self.source {
                Source::Json(event, _) => return input(&mut self.inputs, Some(event), path),
                Source::Native(event, _) => event,
            },
            Root::Node(name) => match self.source {
                Source::Json(_, nodes) => return input(&mut self.inputs, nodes.get(name), path),
                Source::Native(_, nodes) => nodes.get(name).unwrap_or(&V::Blank),
            },
        };
        for key in path {
            value = match value {
                V::Record(r) => r.get(key).unwrap_or(&V::Blank),
                V::Blank => return Ok(V::Blank),
                _ => return Err(format!("cannot read field '{key}' from a scalar")),
            };
        }
        Ok(value.clone())
    }

    fn invoke(&mut self, function: super::calls::Function, count: usize) -> Result<V, Fault> {
        let start = self
            .stack
            .len()
            .checked_sub(count)
            .ok_or("missing function argument")?;
        let value = function.run(&self.stack[start..], self.mode, self.limits.text_bytes)?;
        self.stack.truncate(start);
        Ok(value)
    }

    fn compare_case(&mut self, index: usize) -> Result<V, Fault> {
        let case = self.pop()?;
        let subject = self.bindings.get(index).ok_or("missing subject")?;
        if self.mode.loose() {
            Ok(V::Bool(subject.loose_eq(&case)))
        } else {
            operators::binary(super::Op::Eq, subject, &case, self.mode, 0)
        }
    }
    fn binary(&mut self, op: super::Op) -> Result<V, Fault> {
        let b = self.pop()?;
        let a = self.pop()?;
        operators::binary(op, &a, &b, self.mode, self.limits.text_bytes)
    }

    fn put(&mut self, key: &str, last: bool) -> Result<V, Fault> {
        if key.len() > self.limits.text_bytes {
            return Err(Fault::Limit("text"));
        }
        let value = self.pop()?;
        let V::Record(mut record) = self.pop()? else {
            return Err("expected a record".into());
        };
        record.set(key, value);
        Ok(V::Record(if last { record.sorted() } else { record }))
    }
    fn initial(&self, i: usize) -> Result<V, String> {
        self.slots
            .initial(i)
            .cloned()
            .ok_or_else(|| "unknown initial slot".into())
    }
    fn execute(&mut self, action: &Action) -> Result<bool, Fault> {
        let result = match action {
            Action::Call(function, n) => self.invoke(*function, *n)?,
            Action::Library(body, n) => self.library(body, *n)?,
            Action::Put(key, last) => self.put(key, *last)?,
            Action::Initial(slot) => self.initial(*slot)?,
            Action::Block(_, callback) => callback(&self.pop()?)?,
            Action::Constant(v) => v.clone(),
            Action::Read(root, path) => self.read(root, path)?,
            Action::Coerce(slot) => {
                let value = self.pop()?;
                self.slots.coerce(*slot, value)?
            }
            Action::Store(slot) => {
                let value = self.pop()?;
                self.slots.set(*slot, value)?;
                return Ok(false);
            }
            Action::Binary(op) => self.binary(*op)?,
            Action::Negate => operators::negate(&self.pop()?, self.mode)?,
            Action::Truth => V::Bool(self.test()?),
            Action::Not => V::Bool(!self.test()?),
            Action::IsBlank => V::Bool(matches!(self.pop()?, V::Blank)),
            Action::NoMatch => return Err("no matching case".into()),
            Action::Matches(i) => self.compare_case(*i)?,
            Action::ShortCircuit(on, to) => {
                if self.test()? != *on {
                    return Ok(false);
                }
                self.pc = *to;
                V::Bool(*on)
            }
            Action::StopIf => return Ok(self.test()?),
            _ => {
                self.control(action)?;
                return Ok(false);
            }
        };
        self.push(result)?;
        Ok(false)
    }
    fn control(&mut self, action: &Action) -> Result<(), Fault> {
        match action {
            Action::Begin(kind, end) => self.begin(*kind, *end)?,
            Action::Yield => self.collect_item()?,
            Action::Next(start, test) => {
                let stop = *test && self.test()?;
                self.advance(*start, stop)?;
            }
            Action::Save => {
                if self.bindings.len() >= self.limits.stack {
                    return Err(Fault::Limit("binding"));
                }
                let value = self.pop()?;
                self.bindings.push(value);
            }
            Action::Release(base) => self.bindings.truncate(*base),
            Action::Try(resume) => self.handlers.push(Handler {
                resume: *resume,
                loops: self.loops.len(),
                stack: self.stack.len(),
                bindings: self.bindings.len(),
            }),
            Action::Commit(to) => {
                self.handlers.pop().ok_or("missing error handler")?;
                self.pc = *to;
            }
            Action::Jump(to) => self.pc = *to,
            Action::Unless(to) => {
                if !self.test()? {
                    self.pc = *to;
                }
            }
            _ => return Err("invalid control instruction".into()),
        }
        Ok(())
    }
    fn push(&mut self, result: V) -> Result<(), Fault> {
        if self.stack.len() >= self.limits.stack {
            return Err(Fault::Limit("stack"));
        }
        if matches!(&result,V::Text(s) if s.len()>self.limits.text_bytes) {
            return Err(Fault::Limit("text"));
        }
        self.stack.push(result);
        Ok(())
    }
}

// Convert only the requested subtree, including for large upstream records.
fn input<'a>(
    cache: &mut Vec<(&'a Value, V)>,
    mut value: Option<&'a Value>,
    path: &[String],
) -> Result<V, String> {
    for key in path {
        value = match value {
            Some(Value::Object(record)) => record.get(key),
            Some(Value::Null) | None => return Ok(V::Blank),
            _ => return Err(format!("cannot read field '{key}' from a scalar")),
        };
    }
    let Some(source @ (Value::Object(_) | Value::Array(_))) = value else {
        return Ok(value.map_or(V::Blank, V::from));
    };
    // Input subtrees stay immutable for the entire frame.
    if let Some((_, v)) = cache
        .iter()
        .rev()
        .find(|(key, _)| std::ptr::eq(*key, source))
    {
        return Ok(v.clone());
    }
    let converted = V::from(source);
    if cache.len() == 8 {
        cache.remove(0);
    }
    cache.push((source, converted.clone()));
    Ok(converted)
}
