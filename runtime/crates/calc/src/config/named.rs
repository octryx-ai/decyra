//! Normalize named list entries before scope and dependency analysis.
//! Map-form sets keep their ordinary 'name', 'value' and 'when' outputs.
use super::Item;
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

type Row = BTreeMap<String, Item>;

pub(super) fn entries<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Row>, D::Error> {
    let mut rows = Vec::<Row>::deserialize(d)?;
    for row in &mut rows {
        if !matches!(row.get("name"), Some(Item::Formula(_))) {
            continue;
        }
        if row.len() == 2 && row.contains_key("value") {
            let Some(Item::Formula(name)) = row.remove("name") else {
                unreachable!()
            };
            let value = row.remove("value").expect("key present");
            row.insert(name, value);
        } else if row.contains_key("when")
            && row.contains_key("then")
            && row
                .keys()
                .all(|k| matches!(k.as_str(), "name" | "when" | "then" | "else" | "elif"))
        {
            // A rule name is a label. Its guard is evaluated once by the
            // existing group implementation, even when an assignment changes it.
            row.remove("name");
            let guard = row.remove("when").expect("key present");
            row.insert("if".to_owned(), guard);
        }
    }
    Ok(rows)
}
