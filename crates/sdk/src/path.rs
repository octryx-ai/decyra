//! Dotted field paths from configuration, e.g. `counters.total`.
//! Segments are restricted so they are safe as attribute names.

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path(Vec<String>);

impl Path {
    pub fn parse(text: &str) -> Result<Self, String> {
        let segments: Vec<String> = text.split('.').map(str::to_owned).collect();
        let valid = segments
            .iter()
            .all(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        if valid {
            Ok(Self(segments))
        } else {
            Err(format!(
                "invalid path '{text}': use segments of a-z, A-Z, 0-9, '_' joined by '.'"
            ))
        }
    }

    pub fn segments(&self) -> &[String] {
        &self.0
    }

    /// Sets the value, creating intermediate objects.
    pub fn set(&self, root: &mut Value, value: Value) -> Result<(), String> {
        let (last, parent) = self.parent_mut(root)?;
        parent.insert(last.clone(), value);
        Ok(())
    }

    /// Adds `by` to the number at the path; a missing field counts as 0.
    pub fn increment(&self, root: &mut Value, by: &Value) -> Result<(), String> {
        self.increment_from(root, by, &Value::from(0))
    }

    /// Adds `by`; a missing value starts at `start`.
    pub fn increment_from(
        &self,
        root: &mut Value,
        by: &Value,
        start: &Value,
    ) -> Result<(), String> {
        let (last, parent) = self.parent_mut(root)?;
        let current = parent.get(last).cloned().unwrap_or_else(|| start.clone());
        parent.insert(last.clone(), add(&current, by)?);
        Ok(())
    }

    pub fn remove(&self, root: &mut Value) -> Result<(), String> {
        let (last, parent) = self.parent_mut(root)?;
        parent.remove(last);
        Ok(())
    }

    fn parent_mut<'a>(
        &'a self,
        root: &'a mut Value,
    ) -> Result<(&'a String, &'a mut Map<String, Value>), String> {
        let (last, init) = self.0.split_last().ok_or("empty path")?;
        let mut node = root;
        for segment in init {
            node = object(node)?
                .entry(segment.clone())
                .or_insert_with(|| Value::Object(Map::new()));
        }
        Ok((last, object(node)?))
    }
}

fn object(value: &mut Value) -> Result<&mut Map<String, Value>, String> {
    if value.is_null() {
        *value = Value::Object(Map::new());
    }
    value
        .as_object_mut()
        .ok_or_else(|| "path goes through a non-object value".to_owned())
}

/// Integer arithmetic when both sides are integers, floating point otherwise.
fn add(current: &Value, by: &Value) -> Result<Value, String> {
    if let (Some(a), Some(b)) = (current.as_i64(), by.as_i64()) {
        return a
            .checked_add(b)
            .map(Value::from)
            .ok_or_else(|| "integer overflow".to_owned());
    }
    match (current.as_f64(), by.as_f64()) {
        (Some(a), Some(b)) => Ok(Value::from(a + b)),
        _ => Err("increment needs numbers".to_owned()),
    }
}
