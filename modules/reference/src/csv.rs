//! Reference data as CSV (`format: csv`), as util servers keep currency
//! lists, e.g. `CurrencyListEUR.csv.zip`: a header line, then rows, split at
//! `delimiter` (default `;`); the bytes may be a zip that holds one file.
//! The document is the rows as objects by the header, or with `key` and
//! `value` one object key → value (`{"784": 3.96, "8": 89.6}`); a field that
//! is a number becomes a number.

use std::io::Read as _;

use serde::Deserialize;
use serde_json::{Map, Value};

/// How the rows become a document.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CsvSpec {
    /// The field separator, one character (default `;`).
    #[serde(default)]
    pub delimiter: Option<char>,
    /// With `value`: the column whose field is the key of the document.
    #[serde(default)]
    pub key: Option<String>,
    /// With `key`: the column whose field is the value.
    #[serde(default)]
    pub value: Option<String>,
}

impl CsvSpec {
    pub fn check(&self) -> Result<(), String> {
        match (&self.key, &self.value) {
            (Some(_), Some(_)) | (None, None) => Ok(()),
            _ => Err("csv: `key` and `value` go together".into()),
        }
    }
}

/// The document of CSV `bytes` (or of the one file of a zip).
pub fn document(bytes: &[u8], spec: &CsvSpec) -> Result<Value, String> {
    let text = if bytes.starts_with(b"PK\x03\x04") {
        unzipped(bytes)?
    } else {
        utf8(bytes.to_vec())?
    };
    let delimiter = spec.delimiter.unwrap_or(';');
    let mut lines = (text.lines().enumerate()).filter(|(_, l)| !l.trim().is_empty());
    let (_, header) = lines.next().ok_or("csv: no header line")?;
    let columns: Vec<String> = (header.trim_start_matches('\u{feff}').split(delimiter))
        .map(|c| c.trim().to_owned())
        .collect();
    let pair = match (
        column(&columns, spec.key.as_ref())?,
        column(&columns, spec.value.as_ref())?,
    ) {
        (Some(k), Some(v)) => Some((k, v)),
        _ => None,
    };
    let (mut rows, mut map) = (Vec::new(), Map::new());
    for (n, line) in lines {
        let fields: Vec<&str> = line.split(delimiter).map(str::trim).collect();
        if fields.len() != columns.len() {
            let (got, want) = (fields.len(), columns.len());
            return Err(format!(
                "csv: line {}: {got} fields, the header has {want}",
                n + 1
            ));
        }
        match pair {
            Some((k, v)) => _ = map.insert(fields[k].to_owned(), scalar(fields[v])),
            None => rows.push(row(&columns, &fields)),
        }
    }
    Ok(if pair.is_some() {
        Value::Object(map)
    } else {
        Value::Array(rows)
    })
}

/// The position of column `name` in the header, if one is named.
fn column(columns: &[String], name: Option<&String>) -> Result<Option<usize>, String> {
    (name.map(|n| {
        (columns.iter().position(|c| c == n))
            .ok_or_else(|| format!("csv: no column '{n}' in the header"))
    }))
    .transpose()
}

fn row(columns: &[String], fields: &[&str]) -> Value {
    Value::Object(
        columns
            .iter()
            .zip(fields)
            .map(|(c, f)| (c.clone(), scalar(f)))
            .collect(),
    )
}

fn scalar(field: &str) -> Value {
    (field.parse::<f64>().ok())
        .filter(|x| x.is_finite())
        .and_then(serde_json::Number::from_f64)
        .map_or_else(|| Value::String(field.to_owned()), Value::Number)
}

fn utf8(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|e| format!("csv: not UTF-8: {e}"))
}

/// The one file of a zip.
fn unzipped(bytes: &[u8]) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("csv: zip: {e}"))?;
    let files: Vec<usize> = (0..archive.len())
        .filter(|i| archive.by_index(*i).is_ok_and(|f| f.is_file()))
        .collect();
    let [one] = files[..] else {
        return Err(format!("csv: the zip holds {} files, not one", files.len()));
    };
    let mut out = Vec::new();
    archive
        .by_index(one)
        .map_err(|e| format!("csv: zip: {e}"))?
        .read_to_end(&mut out)
        .map_err(|e| format!("csv: zip: {e}"))?;
    utf8(out)
}
