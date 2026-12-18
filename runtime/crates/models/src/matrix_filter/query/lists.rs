//! Row lists of the query form completed from the model's table types.

use serde_json::{Map, Value};

use super::declared::kind;

/// Row lists take their column names from the table type of their name:
/// a listed one without `columns`, and one the filters read that is not
/// listed but declared as a table. Written `columns` win.
pub(super) fn list_columns(
    out: &mut Map<String, Value>,
    types: &Map<String, Value>,
    used: &[String],
) {
    let table = |name: &str| -> Option<Value> {
        let t = types.get(name).filter(|t| kind(t) == "matrix")?;
        let columns = t["spec"]["columns"].as_array()?;
        Some(columns.iter().map(|c| c["name"].clone()).collect())
    };
    let mut lists = match out.remove("lists") {
        Some(Value::Array(lists)) => lists,
        _ => Vec::new(),
    };
    for list in &mut lists {
        let bare = list
            .get("columns")
            .is_none_or(|c| c.as_array().is_some_and(Vec::is_empty));
        if let Some(columns) = list["name"].as_str().filter(|_| bare).and_then(table) {
            list["columns"] = columns;
        }
    }
    for name in used {
        let listed = lists.iter().any(|l| l["name"] == name.as_str());
        if let Some(columns) = table(name).filter(|_| !listed) {
            lists.push(serde_json::json!({"name": name, "columns": columns}));
        }
    }
    if !lists.is_empty() {
        out.insert("lists".into(), Value::Array(lists));
    }
}
