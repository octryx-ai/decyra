//! The table types `row` and `rows` names take from the block, where the
//! model types the fields: a matrix with a column per field (`row`) or per
//! `rows` column, at most as many rows as the result holds items.

use decyra_values::ports::Ports;
use serde_json::{Value, json};

use super::super::super::super::RowsOf;

/// One row with a column per field of record result `name`, each of the
/// type the model gives every field.
pub(super) fn row(ports: &Ports, name: &str) -> Option<Value> {
    let ty = ports.field_types.get(name)?;
    let columns: Vec<Value> = (ports.fields.get(name)?.iter())
        .map(|field| column(field, ty))
        .collect();
    Some(json!({"type": "matrix", "spec": {"columns": columns}}))
}

/// A row per item of list result `rows.of`, a column per `rows` column of
/// its item field's type; none unless the model types every one.
pub(super) fn rows(ports: &Ports, rows: &RowsOf) -> Option<Value> {
    let types = ports.item_types.get(&rows.of)?;
    let columns = (rows.columns.iter())
        .map(|c| types.get(c.path()).map(|ty| column(c.name(), ty)))
        .collect::<Option<Vec<Value>>>()?;
    let mut spec = json!({"columns": columns});
    if let Some(most) = ports.item_max.get(&rows.of) {
        spec["maxRows"] = json!(most);
    }
    Some(json!({"type": "matrix", "spec": spec}))
}

/// A column named `name` of type `ty` (`{type, min, max, categories}`).
fn column(name: &str, ty: &Value) -> Value {
    let mut column = ty.clone();
    column["name"] = json!(name);
    column
}
