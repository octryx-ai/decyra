//! An included `.csv` file: a list of records, one per row, keyed by the
//! header row. Every cell is text as written (a number stays `"0042"`), an
//! empty cell is `""`; quoting as RFC 4180 (a cell with `,` or a line break
//! in `"…"`). A table people keep in a spreadsheet, such as a lookup list,
//! reads as one line per row.

use serde_json::{Map, Value};

pub(super) fn records(text: &str) -> Result<Value, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .trim(csv::Trim::None)
        .flexible(true)
        .from_reader(text.as_bytes());
    let header: Vec<String> = (reader.headers().map_err(|e| e.to_string())?)
        .iter()
        .map(str::to_owned)
        .collect();
    if header.is_empty() || header.iter().any(String::is_empty) {
        return Err("the first row names every column".into());
    }
    let mut rows = Vec::new();
    for (i, record) in reader.records().enumerate() {
        let record = record.map_err(|e| format!("row {}: {e}", i + 2))?;
        if record.len() != header.len() {
            return Err(format!(
                "row {}: {} cells, the header has {}",
                i + 2,
                record.len(),
                header.len()
            ));
        }
        let row: Map<String, Value> = (header.iter().zip(record.iter()))
            .map(|(k, v)| (k.clone(), Value::String(v.to_owned())))
            .collect();
        rows.push(Value::Object(row));
    }
    Ok(Value::Array(rows))
}
