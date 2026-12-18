//! Records as lines: JSON Lines (one JSON object and `\n` per record) or
//! CSV after RFC 4180 (a fixed column list, `,` between fields, CRLF after
//! each record, a field in double quotes when it holds `,`, `"`, CR or LF,
//! a `"` inside doubled).

use serde_json::Value;

/// How a file holds its records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    JsonLines,
    Csv { columns: Vec<String>, header: bool },
}

impl Format {
    /// What every new file starts with: the CSV header, if any.
    pub fn header(&self) -> Vec<u8> {
        match self {
            Self::Csv {
                columns,
                header: true,
            } => {
                let mut line = Vec::new();
                row(&mut line, columns.iter().map(String::as_str));
                line
            }
            _ => Vec::new(),
        }
    }

    /// Appends `records` (an object or a list of objects) to `out`;
    /// returns how many there were.
    pub fn encode(&self, records: &Value, out: &mut Vec<u8>) -> Result<usize, String> {
        let items = match records {
            Value::Array(items) => items.as_slice(),
            one => std::slice::from_ref(one),
        };
        for (i, record) in items.iter().enumerate() {
            let Value::Object(fields) = record else {
                return Err(format!("records: item {i} is not an object"));
            };
            match self {
                Self::JsonLines => {
                    serde_json::to_writer(&mut *out, record).map_err(|e| e.to_string())?;
                    out.push(b'\n');
                }
                Self::Csv { columns, .. } => {
                    let cells: Vec<String> = (columns.iter())
                        .map(|c| cell(fields.get(c.as_str())))
                        .collect();
                    row(out, cells.iter().map(String::as_str));
                }
            }
        }
        Ok(items.len())
    }
}

/// A field's text: missing and `null` are empty, a text is itself, every
/// other value its JSON text (`12.5`, `true`, `[1,2]`).
fn cell(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn row<'a>(out: &mut Vec<u8>, cells: impl Iterator<Item = &'a str>) {
    for (i, text) in cells.enumerate() {
        if i > 0 {
            out.push(b',');
        }
        if text.contains([',', '"', '\r', '\n']) {
            out.push(b'"');
            out.extend_from_slice(text.replace('"', "\"\"").as_bytes());
            out.push(b'"');
        } else {
            out.extend_from_slice(text.as_bytes());
        }
    }
    out.extend_from_slice(b"\r\n");
}
