//! Tests of the `block` entry: binding by name and the result shapes.

use decyra_values::ports::Ports;
use serde_json::json;

use crate::config::{Blocks, SetDef, entries};
use crate::set::Entry;

fn ports(name: &str) -> Result<Option<Ports>, String> {
    let path = |p: &[&str]| p.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    match name {
        "filter" => Ok(Some(Ports {
            inputs: vec![
                path(&["rows", "hist"]),
                path(&["from", "now"]),
                path(&["from", "limit"]),
            ],
            outputs: vec!["n".into(), "last".into()],
            ..Ports::default()
        })),
        "rules" => Ok(Some(Ports {
            inputs: vec![path(&["x"])],
            outputs: vec!["level".into(), "fired".into(), "all".into()],
            fields: [("level", ["low", "high"]), ("all", ["r1", "r2"])]
                .map(|(n, f)| (n.to_owned(), f.map(str::to_owned).to_vec()))
                .into(),
            items: [("fired".to_owned(), path(&["term", "degree", "data.id"]))].into(),
            ..Ports::default()
        })),
        "script" => Ok(None),
        other => Err(format!(
            "block '{other}': the bundle declares no such block"
        )),
    }
}

/// The entries as `(name, formula)` and the written entry of each.
type Expanded = (Vec<(String, String)>, Vec<usize>);

fn expand(set: serde_json::Value) -> Result<Expanded, String> {
    let set: SetDef = serde_json::from_value(set).unwrap();
    let x = entries(&set, &|_| Err("no files".into()), Blocks::Known(&ports))?;
    let pairs = (x.entries.into_iter())
        .map(|e| match e {
            Entry::Assign { name, formula } => (name, formula),
            Entry::StopIf(text) => ("stopIf".into(), text),
        })
        .collect();
    Ok((pairs, x.origins))
}

/// Each field the block reads is the set's name of the same name (or
/// what `with` says), each result goes to the name of the same name (or
/// the one `into` says); the entries count as one written entry.
#[test]
fn a_block_entry_is_bound_by_name() {
    let (entries, origins) = expand(json!([
        {"a": "1"},
        {"block": "filter", "with": {"limit": "a * 2"}, "into": {"count": "n"}},
        {"b": "count + 1"}
    ]))
    .unwrap();
    let text: Vec<String> = entries.iter().map(|(n, f)| format!("{n}: {f}")).collect();
    assert_eq!(
        text,
        [
            "a: 1",
            "block__1: BLOCK(\"filter\", RECORD(\"rows\", RECORD(\"hist\", hist), \"from\", RECORD(\"now\", now, \"limit\", a * 2)))",
            "count: GET(block__1, \"n\")",
            "last: GET(block__1, \"last\")",
            "b: count + 1",
        ]
    );
    assert_eq!(origins, [1, 2, 2, 2, 3]);
}

/// `as` keeps the whole result under a name; then only what `into`
/// names is assigned. In a group the entries run under its condition.
#[test]
fn as_keeps_the_result_and_a_group_guards_the_entries() {
    let (entries, _) = expand(json!([
        {"if": "TRUE", "then": [{"block": "filter", "as": "r", "into": {"x": "last"}}]}
    ]))
    .unwrap();
    assert_eq!(entries[1].0, "r");
    assert!(
        entries[1].1.starts_with("IF(if__1, BLOCK(\"filter\","),
        "{}",
        entries[1].1
    );
    assert_eq!(
        entries[2],
        ("x".into(), "IF(if__1, GET(r, \"last\"), x)".into())
    );
    assert_eq!(entries.len(), 3);
}

#[test]
fn what_the_block_does_not_read_or_give_is_refused() {
    let error = |set| expand(set).unwrap_err();
    let unread = error(json!([{"block": "filter", "with": {"nope": "1"}}]));
    assert!(
        unread.contains("block 'filter': it reads no 'nope'"),
        "{unread}"
    );
    let ungiven = error(json!([{"block": "filter", "into": {"x": "nope"}}]));
    assert!(ungiven.contains("it gives no 'nope'"), "{ungiven}");
    let silent = error(json!([{"block": "script"}]));
    assert!(
        silent.contains("does not tell what it reads and gives"),
        "{silent}"
    );
    let missing = error(json!([{"block": "other"}]));
    assert!(missing.contains("no such block"), "{missing}");
    let key = error(json!([{"block": "filter", "from": {"a": "b"}}]));
    assert!(key.contains("not 'from'"), "{key}");
}

/// A record result as a name per field and as one row, a list result as
/// rows; such a result is not also assigned by its own name.
#[test]
fn results_take_another_shape() {
    let (entries, origins) = expand(json!([{
        "block": "rules",
        "spread": ["level"],
        "row": {"degrees": "all"},
        "rows": {"hits": {"of": "fired", "columns": ["data.id", "degree"]}}
    }]))
    .unwrap();
    let text: Vec<String> = entries.iter().map(|(n, f)| format!("{n}: {f}")).collect();
    assert_eq!(
        text,
        [
            "block__1: BLOCK(\"rules\", RECORD(\"x\", x))",
            "block__2: GET(block__1, \"level\")",
            "level_low: GET(block__2, \"low\")",
            "level_high: GET(block__2, \"high\")",
            "block__3: GET(block__1, \"all\")",
            "degrees: LIST(LIST(GET(block__3, \"r1\"), GET(block__3, \"r2\")))",
            "hits: MAP(GET(block__1, \"fired\"), LAMBDA(r, LIST(GET(GET(r, \"data\"), \"id\"), GET(r, \"degree\"))))",
        ]
    );
    assert!(origins.iter().all(|o| *o == 1), "{origins:?}");
}

#[test]
fn a_shape_the_block_cannot_give_is_refused() {
    let error = |entry: serde_json::Value| expand(json!([entry])).unwrap_err();
    let list = error(json!({"block": "rules", "spread": ["fired"]}));
    assert!(list.contains("it gives no record 'fired'"), "{list}");
    let record = error(json!({"block": "rules", "rows": {"t": {"of": "level", "columns": []}}}));
    assert!(record.contains("no list of records 'level'"), "{record}");
    let column =
        error(json!({"block": "rules", "rows": {"t": {"of": "fired", "columns": ["id"]}}}));
    assert!(
        column.contains("an item of 'fired' has no 'id'"),
        "{column}"
    );
}
