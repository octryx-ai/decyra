//! Tables the host shares with plugins: loaded once from a bundle file
//! (JSON `{key: {column: number | text | [numbers] | null}}`), kept by
//! content hash so revisions and steps with the same file share one copy,
//! and read in place by index. Rows hold sparse cells sorted by column.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde_json::Value;

/// One cell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cell {
    Number(f64),
    Text(String),
    Vector(Vec<f64>),
}

#[derive(Debug, Default)]
pub(crate) struct Table {
    columns: HashMap<String, u32>,
    names: Vec<String>,
    keys: HashMap<String, u32>,
    rows: Vec<Vec<(u32, Cell)>>,
}

impl Table {
    /// The table in `bytes`, shared with every other user of the same bytes.
    pub fn shared(bytes: &[u8]) -> Result<Arc<Self>, String> {
        static TABLES: OnceLock<Mutex<HashMap<String, Weak<Table>>>> = OnceLock::new();
        let key = decyra_sdk::sha256_hex(bytes);
        let mut tables = TABLES
            .get_or_init(Mutex::default)
            .lock()
            .map_err(|e| e.to_string())?;
        if let Some(table) = tables.get(&key).and_then(Weak::upgrade) {
            return Ok(table);
        }
        let table = Arc::new(Self::parse(bytes)?);
        tables.retain(|_, t| t.strong_count() > 0);
        tables.insert(key, Arc::downgrade(&table));
        Ok(table)
    }

    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let rows: serde_json::Map<String, Value> =
            serde_json::from_slice(bytes).map_err(|e| format!("not a JSON table: {e}"))?;
        let mut table = Self::default();
        for (key, row) in rows {
            let Value::Object(cells) = row else {
                return Err(format!("row '{key}' must be an object"));
            };
            let mut parsed = Vec::with_capacity(cells.len());
            for (column, value) in &cells {
                if let Some(cell) =
                    cell(value).map_err(|e| format!("row '{key}', column '{column}': {e}"))?
                {
                    parsed.push((table.intern(column), cell));
                }
            }
            parsed.sort_by_key(|(column, _)| *column);
            table
                .keys
                .insert(key, u32::try_from(table.rows.len()).unwrap_or(u32::MAX));
            table.rows.push(parsed);
        }
        Ok(table)
    }

    fn intern(&mut self, column: &str) -> u32 {
        if let Some(at) = self.columns.get(column) {
            return *at;
        }
        let at = u32::try_from(self.names.len()).unwrap_or(u32::MAX);
        self.columns.insert(column.to_owned(), at);
        self.names.push(column.to_owned());
        at
    }

    pub fn column(&self, name: &str) -> Option<u32> {
        self.columns.get(name).copied()
    }

    pub fn column_name(&self, at: u32) -> &str {
        self.names.get(at as usize).map_or("", String::as_str)
    }

    pub fn row(&self, key: &str) -> Option<u32> {
        self.keys.get(key).copied()
    }

    pub fn cell(&self, row: u32, column: u32) -> Option<&Cell> {
        let cells = self.rows.get(row as usize)?;
        let at = cells.binary_search_by_key(&column, |(c, _)| *c).ok()?;
        Some(&cells[at].1)
    }

    pub fn cells(&self, row: u32) -> &[(u32, Cell)] {
        self.rows.get(row as usize).map_or(&[], Vec::as_slice)
    }
}

fn cell(value: &Value) -> Result<Option<Cell>, String> {
    Ok(Some(match value {
        Value::Null => return Ok(None),
        Value::Number(n) => Cell::Number(n.as_f64().ok_or("not an f64")?),
        Value::String(t) => Cell::Text(t.clone()),
        Value::Array(items) => Cell::Vector(
            items
                .iter()
                .map(|i| i.as_f64().ok_or_else(|| "a vector of numbers".to_owned()))
                .collect::<Result<_, _>>()?,
        ),
        _ => return Err("number, text, vector or null expected".into()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_bytes_share_one_table() {
        let bytes = br#"{"a": {"n": 3, "u": [1.0, 2.0], "s": "x", "z": null}, "b": {"n": 4}}"#;
        let (one, two) = (
            Table::shared(bytes).expect("valid"),
            Table::shared(bytes).expect("valid"),
        );
        assert!(Arc::ptr_eq(&one, &two), "no second copy");
        let (a, n, u) = (
            one.row("a").expect("a"),
            one.column("n").expect("n"),
            one.column("u").expect("u"),
        );
        assert_eq!(one.cell(a, n), Some(&Cell::Number(3.0)));
        assert_eq!(one.cell(a, u), Some(&Cell::Vector(vec![1.0, 2.0])));
        assert_eq!(one.column("z"), None, "null cells are left out");
        assert!(Table::shared(br#"{"a": 1}"#).is_err());
    }
}
