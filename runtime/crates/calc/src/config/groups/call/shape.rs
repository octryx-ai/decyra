//! The results of a `block` entry (`call.rs`) in another shape: a record
//! result as one name per field or as one row, a list result as rows.
//!
//! ```yaml
//! - block: rules
//!   spread: [level]            # level_<field> <- each field of record `level`
//!   row: {codes: action}       # codes <- the fields of record `action` as one row
//!   rows:                      # hits <- one row per item of list `fired`
//!     hits: {of: fired, columns: [data.id, degree]}
//! ```
//!
//! The block tells the fields and their order (`Ports::fields`,
//! `Ports::items`). A result named here is not also assigned to the name
//! of the same name.

use std::collections::BTreeMap;

use decyra_values::ports::Ports;

use super::super::super::{Item, RowsOf};
use super::super::{Frame, Out, assign, target};

mod types;

pub(super) const KEYS: [&str; 3] = ["spread", "row", "rows"];

pub(super) struct Shapes<'a> {
    spread: &'a [String],
    /// A name of the set and the record result it is the row of.
    row: Vec<(&'a str, &'a str)>,
    rows: Vec<(&'a str, &'a RowsOf)>,
}

impl<'a> Shapes<'a> {
    /// The shapes the entry asks for, checked against what the block gives.
    pub fn of(map: &'a BTreeMap<String, Item>, ports: &Ports) -> Result<Self, String> {
        let spread: &[String] = match map.get("spread") {
            None => &[],
            Some(Item::Results(names)) => names,
            Some(_) => return Err("`spread` is a list of results".into()),
        };
        let row: Vec<(&str, &str)> = match map.get("row") {
            None => Vec::new(),
            Some(Item::Names(m)) => m.iter().map(|(n, r)| (n.as_str(), r.as_str())).collect(),
            Some(_) => return Err("`row` is a map of names".into()),
        };
        let rows: Vec<(&str, &RowsOf)> = match map.get("rows") {
            None => Vec::new(),
            Some(Item::Rows(m)) => m.iter().map(|(n, r)| (n.as_str(), r)).collect(),
            Some(_) => return Err("`rows` gives each name `of` and `columns`".into()),
        };
        let records = spread.iter().map(String::as_str);
        let mut records = records.chain(row.iter().map(|(_, r)| *r));
        if let Some(r) = records.find(|r| !ports.fields.contains_key(*r)) {
            return Err(format!("it gives no record '{r}'"));
        }
        for (_, r) in &rows {
            let item = (ports.items.get(&r.of))
                .ok_or_else(|| format!("it gives no list of records '{}'", r.of))?;
            if let Some(c) = r
                .columns
                .iter()
                .find(|c| !item.iter().any(|f| f == c.path()))
            {
                return Err(format!("an item of '{}' has no '{}'", r.of, c.path()));
            }
        }
        Ok(Self { spread, row, rows })
    }

    /// Whether `result` is given a shape here.
    pub fn takes(&self, result: &str) -> bool {
        self.spread.iter().any(|r| r == result)
            || self.row.iter().any(|(_, r)| *r == result)
            || self.rows.iter().any(|(_, r)| r.of == result)
    }

    /// The entries of the shapes, reading the block's result `result`.
    pub fn entries(&self, result: &str, ports: &Ports, frame: &Frame, out: &mut Out<'_>) {
        for name in self.spread {
            let record = part(result, name, frame, out);
            for field in &ports.fields[name] {
                let to = target(&format!("{name}_{field}"), frame, out);
                if let Some(ty) = ports.field_types.get(name) {
                    out.x.derived.insert(to.clone(), ty.clone());
                }
                assign(to, format!("GET({record}, \"{field}\")"), frame, out);
            }
        }
        for (to, name) in &self.row {
            let record = part(result, name, frame, out);
            let cells = ports.fields[*name].iter();
            let cells: Vec<String> = cells.map(|f| cell(&record, f)).collect();
            let to = target(to, frame, out);
            if let Some(ty) = types::row(ports, name) {
                out.x.derived.insert(to.clone(), ty);
            }
            assign(to, format!("LIST(LIST({}))", cells.join(", ")), frame, out);
        }
        for (to, rows) in &self.rows {
            let cells: Vec<String> = rows.columns.iter().map(|c| cell("r", c.path())).collect();
            let row = format!("LAMBDA(r, LIST({}))", cells.join(", "));
            let to = target(to, frame, out);
            if let Some(ty) = types::rows(ports, rows) {
                out.x.derived.insert(to.clone(), ty);
            }
            let list = format!("GET({result}, \"{}\")", rows.of);
            assign(to, format!("MAP({list}, {row})"), frame, out);
        }
    }
}

/// The record result `name` under a hidden name.
fn part(result: &str, name: &str, frame: &Frame, out: &mut Out<'_>) -> String {
    let record = out.hidden("block");
    let formula = format!("GET({result}, \"{name}\")");
    assign(record.clone(), formula, frame, out);
    record
}

/// `GET(GET(r, "data"), "id")` for the field `data.id` of `r`.
fn cell(of: &str, field: &str) -> String {
    let get = |inner: String, part: &str| format!("GET({inner}, \"{part}\")");
    field.split('.').fold(of.to_owned(), get)
}
