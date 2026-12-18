use super::{Cell, Fault, Frame, Limits, Map, Program, Source, V, Value};
use serde_json::json;
impl Program {
    pub fn run(
        &self,
        event: &Value,
        nodes: &Map<String, Value>,
        now: i64,
    ) -> Result<Value, String> {
        self.run_with(event, nodes, now, Limits::default())
    }

    pub fn run_with(
        &self,
        event: &Value,
        nodes: &Map<String, Value>,
        now: i64,
        limits: Limits,
    ) -> Result<Value, String> {
        self.run_context(event, nodes, &json!({"now":now}), limits, None)
    }
    pub fn run_context(
        &self,
        event: &Value,
        nodes: &Map<String, Value>,
        meta: &Value,
        limits: Limits,
        deadline: Option<std::time::Instant>,
    ) -> Result<Value, String> {
        self.execute(Source::Json(event, nodes), V::from(meta), limits, deadline)
    }

    pub fn run_values(
        &self,
        event: &V,
        nodes: &decyra_values::native::Record,
        meta: V,
        limits: Limits,
        deadline: Option<std::time::Instant>,
    ) -> Result<Value, String> {
        self.execute(Source::Native(event, nodes), meta, limits, deadline)
    }

    fn execute(
        &self,
        source: Source<'_>,
        meta: V,
        limits: Limits,
        deadline: Option<std::time::Instant>,
    ) -> Result<Value, String> {
        let mut frame = Frame {
            inputs: Vec::new(),
            deadline,
            depth: 0,
            remaining: &Cell::new(limits.instructions),
            source,
            meta,
            slots: self.layout.start(),
            stack: Vec::new(),
            bindings: Vec::new(),
            handlers: Vec::new(),
            loops: Vec::new(),
            mode: self.mode,
            limits,
            pc: 0,
        };
        frame.evaluate(&self.code).map_err(|e| match e {
            Fault::Formula(m) => m,
            Fault::Limit(k) => format!("{k} limit exceeded"),
        })?;
        if let Some(outputs) = &self.outputs {
            if !frame.stack.is_empty() {
                return Err("unexpected stack value".into());
            }
            let mut record = Map::new();
            for (name, slot) in outputs {
                let value = frame.slots.get(*slot).ok_or("missing output slot")?;
                if self.keep_blank || !matches!(value, V::Blank) {
                    record.insert(name.clone(), value.to_json());
                }
            }
            Ok(Value::Object(record))
        } else if frame.stack.len() == 1 {
            Ok(frame.pop()?.to_json())
        } else {
            Err("missing formula result".into())
        }
    }
}
