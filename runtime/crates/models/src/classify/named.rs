//! Named tables of a classify model: `tables: {countries: [...]}` once, and
//! each classifier that reads one names it (`table: countries`, or
//! `table: [a, b]`: the rows of a, then b). A table is a list of entries
//! (e.g. `{include: countries.csv}` with the columns `values` and `to`), or
//! `{entries, …}` with classifier settings (`numericRanges`, `categories`,
//! `default`, …) and `rowDefaults` for its rows (`ignoreCase`, `wildcards`).
//!
//! Resolved when the model is read, before `defaults` are filled: a
//! classifier's own setting wins over its table's, the table's over
//! `defaults`. A classifier's own `entries` come first, then the table rows
//! (a value with two targets needs `overlap: firstWins`, then the first wins).
//! Without `categories` anywhere, a classifier with `target: index` gets
//! the `to` values in first-appearance order (its `default` last).

use serde_json::{Map, Value};

/// The classifier settings a table may carry.
const SETTINGS: [&str; 8] = [
    "target",
    "categories",
    "precedence",
    "overlap",
    "numericRanges",
    "default",
    "numberText",
    "nonNumber",
];

/// Each classifier's `table` replaced by the tables' rows and settings;
/// `tables` taken off the model. `defaults` only decide the target.
pub fn resolve(
    model: &mut Map<String, Value>,
    defaults: &Map<String, Value>,
) -> Result<(), String> {
    let tables = match model.remove("tables") {
        None => Map::new(),
        Some(Value::Object(tables)) => tables,
        Some(_) => return Err("`tables` maps a name to a table".into()),
    };
    let Some(Value::Array(classifiers)) = model.get_mut("classifiers") else {
        return Ok(());
    };
    for classifier in classifiers.iter_mut().filter_map(Value::as_object_mut) {
        let Some(names) = classifier.remove("table") else {
            continue;
        };
        let at = (classifier.get("name").and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        let names: Vec<&str> = match &names {
            Value::String(name) => vec![name.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => {
                return Err(format!(
                    "classifier '{at}': `table` names a table or lists several"
                ));
            }
        };
        let mut rows = match classifier.remove("entries") {
            Some(Value::Array(own)) => own,
            None => Vec::new(),
            Some(_) => return Err(format!("classifier '{at}': `entries` is a list")),
        };
        for name in names {
            let table = tables
                .get(name)
                .ok_or_else(|| format!("classifier '{at}': no table '{name}' in `tables`"))?;
            take_table(classifier, &mut rows, table, name)?;
        }
        derive_categories(classifier, &rows, defaults);
        classifier.insert("entries".into(), Value::Array(rows));
    }
    Ok(())
}

/// Appends a table's rows (with its `rowDefaults`) and gives the classifier
/// each setting of the table it does not have yet.
fn take_table(
    classifier: &mut Map<String, Value>,
    rows: &mut Vec<Value>,
    table: &Value,
    name: &str,
) -> Result<(), String> {
    let (entries, settings) = match table {
        Value::Array(entries) => (entries.clone(), Map::new()),
        Value::Object(t) => {
            let mut t = t.clone();
            let entries = match t.remove("entries") {
                Some(Value::Array(e)) => e,
                None => Vec::new(),
                Some(_) => return Err(format!("table '{name}': `entries` is a list")),
            };
            (entries, t)
        }
        _ => {
            return Err(format!(
                "table '{name}': a list of entries or `{{entries, …}}`"
            ));
        }
    };
    let row_defaults = settings.get("rowDefaults").and_then(Value::as_object);
    for mut row in entries {
        if let (Some(fill), Some(row)) = (row_defaults, row.as_object_mut()) {
            for (k, v) in fill {
                row.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        rows.push(row);
    }
    for (k, v) in &settings {
        if k == "rowDefaults" {
            continue;
        }
        if !SETTINGS.contains(&k.as_str()) {
            return Err(format!(
                "table '{name}': no setting '{k}' (one of {SETTINGS:?}, rowDefaults, entries)"
            ));
        }
        classifier.entry(k.clone()).or_insert_with(|| v.clone());
    }
    Ok(())
}

/// `categories` of a classifier reading a table that has none: for
/// `index` its `to` values in first-appearance order, then its `default`;
/// for `name` its `default` first, then the `to` values.
fn derive_categories(
    classifier: &mut Map<String, Value>,
    rows: &[Value],
    defaults: &Map<String, Value>,
) {
    let setting = |k: &str| classifier.get(k).or_else(|| defaults.get(k));
    let index = match setting("target").and_then(Value::as_str) {
        Some("index") => true,
        None | Some("name") => false,
        Some(_) => return,
    };
    if setting("categories").is_some() {
        return;
    }
    let mut categories: Vec<Value> = Vec::new();
    let rows = rows.iter().filter_map(|r| r.get("to"));
    let default = setting("default");
    let tos: Vec<&Value> = if index {
        rows.chain(default).collect()
    } else {
        default.into_iter().chain(rows).collect()
    };
    for to in tos {
        if to.is_string() && !categories.contains(to) {
            categories.push(to.clone());
        }
    }
    classifier.insert("categories".into(), Value::Array(categories));
}

#[cfg(test)]
mod tests {
    use crate::Dynamic;
    #[cfg(not(feature = "legacy-rhai"))]
    use crate::native::Scalar;
    use serde_json::json;

    use super::super::Classifiers;

    fn texts(c: &Classifiers, inputs: &[&str]) -> Vec<String> {
        let inputs: Vec<Option<Dynamic>> = inputs.iter().map(|i| Some((*i).into())).collect();
        (c.evaluate(&inputs).into_iter())
            .map(|v| v.into_string().unwrap_or_else(|_| "<none>".into()))
            .collect()
    }

    #[test]
    fn classifiers_share_a_named_table() {
        let model = json!({
            "defaults": {"default": "other"},
            "tables": {
                "countries": [{"values": "CH", "to": "home"}, {"values": ["DE", "AT"], "to": "near"}],
                "bands": {"categories": ["low", "high"], "entries": [{"values": ["a"], "to": "high"}]}
            },
            "classifiers": [
                {"name": "card_country", "field": "CARD", "table": "countries"},
                {"name": "ip_country", "field": "IP", "table": "countries"},
                {"name": "band", "table": "bands", "default": "low"},
                {"name": "own", "entries": [{"values": ["x"], "to": "y"}]}
            ]
        });
        let c = Classifiers::parse(&model).unwrap();
        assert_eq!(
            texts(&c, &["CH", "AT", "a", "x"]),
            ["home", "near", "high", "y"]
        );
        assert_eq!(
            texts(&c, &["FR", "CH", "b", "z"]),
            ["other", "home", "low", "other"]
        );
    }

    #[test]
    fn own_entries_first_then_the_tables_in_order() {
        let model = json!({
            "tables": {"a": [{"values": ["x"], "to": "from_a"}], "b": [{"values": ["x", "y"], "to": "from_b"}]},
            "classifiers": [
                {"name": "joined", "field": "J", "table": ["a", "b"], "overlap": "firstWins"},
                {"name": "own", "field": "O", "table": "a", "overlap": "firstWins", "entries": [{"values": ["x"], "to": "mine"}]}
            ]
        });
        let c = Classifiers::parse(&model).unwrap();
        assert_eq!(texts(&c, &["x", "x"]), ["from_a", "mine"]);
        assert_eq!(texts(&c, &["y", "y"]), ["from_b", "<none>"]);
        // Without `overlap: firstWins` a value with two targets stays an error.
        let strict = json!({"tables": {"a": [{"values": ["x"], "to": "from_a"}]},
            "classifiers": [{"name": "c", "table": "a", "entries": [{"values": ["x"], "to": "mine"}]}]});
        let refused = Classifiers::parse(&strict).err().unwrap();
        assert!(refused.contains("has two targets"), "{refused}");
    }

    #[test]
    fn settings_classifier_over_table_over_defaults() {
        let model = json!({
            "defaults": {"default": "d", "numericRanges": false},
            "tables": {"r": {"numericRanges": true, "default": "t",
                "entries": [{"values": ["1-5"], "to": "low"}]}},
            "classifiers": [
                {"name": "by_table", "field": "A", "table": "r"},
                {"name": "own", "field": "B", "table": "r", "default": "o"}
            ]
        });
        let c = Classifiers::parse(&model).unwrap();
        assert_eq!(texts(&c, &["3", "9"]), ["low", "o"]);
        assert_eq!(texts(&c, &["9", "3"]), ["t", "low"]);
    }

    #[test]
    fn row_defaults_and_text_flags() {
        let model = json!({
            "tables": {
                "folded": {"rowDefaults": {"ignoreCase": true}, "entries": [{"values": ["ab"], "to": "hit"}]},
                "csv": [{"values": "cd", "to": "hit", "ignoreCase": "true"}]
            },
            "classifiers": [{"name": "f", "field": "F", "table": "folded"}, {"name": "c", "field": "C", "table": "csv"}]
        });
        let c = Classifiers::parse(&model).unwrap();
        assert_eq!(texts(&c, &["AB", "CD"]), ["hit", "hit"]);
        let wrong = json!({"tables": {"t": [{"values": "a", "to": "b", "ignoreCase": "yes"}]},
            "classifiers": [{"name": "c", "table": "t"}]});
        assert!(Classifiers::parse(&wrong).is_err());
    }

    #[test]
    fn an_index_classifier_without_categories_derives_them() {
        let model = json!({
            "tables": {"t": [{"values": ["a"], "to": "high"}, {"values": ["b"], "to": "low"}, {"values": ["c"], "to": "high"}]},
            "classifiers": [{"name": "i", "table": "t", "target": "index", "default": "none"}]
        });
        let c = Classifiers::parse(&model).unwrap();
        let got: Vec<String> = ["a", "b", "z"]
            .iter()
            .map(|v| {
                crate::fixtures::output(&c.evaluate(&[Some((*v).into())]).remove(0)).to_string()
            })
            .collect();
        assert_eq!(got, ["0", "1", "2"]);
    }

    #[test]
    fn an_unknown_table_or_setting_is_refused() {
        let unknown = json!({"classifiers": [{"name": "c", "table": "nope"}]});
        let refused = Classifiers::parse(&unknown).err().unwrap();
        assert!(refused.contains("no table 'nope'"), "{refused}");
        let setting = json!({"tables": {"t": {"field": "x", "entries": []}}, "classifiers": [{"name": "c", "table": "t"}]});
        let refused = Classifiers::parse(&setting).err().unwrap();
        assert!(refused.contains("no setting 'field'"), "{refused}");
    }
}
