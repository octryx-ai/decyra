//! `{name}` placeholders in resource names (table names, queue URLs), filled
//! from a key or parameter object, e.g. `profiles-{tenant}`. Values are
//! restricted to `[A-Za-z0-9_.-]`, so they can only name, never redirect.

use serde_json::{Map, Value};

pub fn has_placeholders(template: &str) -> bool {
    template.contains('{')
}

pub fn fill_placeholders(template: &str, params: &Map<String, Value>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find('}')
            .map(|i| start + i)
            .ok_or("unclosed '{' in a name")?;
        let field = &rest[start + 1..end];
        let part = match params.get(field) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => return Err(format!("no value for '{{{field}}}'")),
        };
        if part.is_empty()
            || !part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        {
            return Err(format!("'{field}' is not usable in a name"));
        }
        out.push_str(&part);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}
