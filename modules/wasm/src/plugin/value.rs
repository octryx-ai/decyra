//! Values between pipelines (JSON) and plugins (flat node trees), shaped
//! by the kinds a block declares.

use decyra_sdk::contract::ValueType;
use serde_json::{Map, Number, Value};

use super::bindings::{Field, Node};

/// Deepest nesting a value may have on the wire (as in the SDK).
const MAX_DEPTH: usize = 128;

/// `value` as wire nodes, checked against `kind`; `null` is absent.
pub(crate) fn to_nodes(value: &Value, kind: ValueType) -> Result<Vec<Node>, String> {
    if !value.is_null() && !kind.admits(value) {
        return Err(format!("expected {kind}, found {}", ValueType::of(value)));
    }
    let mut nodes = Vec::new();
    push(value, kind == ValueType::Vector, &mut nodes);
    Ok(nodes)
}

fn push(value: &Value, vector: bool, nodes: &mut Vec<Node>) -> u32 {
    let index = nodes.len();
    nodes.push(Node::Absent);
    nodes[index] = match value {
        Value::Null => Node::Absent,
        Value::Bool(b) => Node::Boolean(*b),
        Value::Number(n) => Node::Number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => Node::Text(s.clone()),
        Value::Array(items) if vector => {
            Node::Vector(items.iter().filter_map(Value::as_f64).collect())
        }
        Value::Array(items) => Node::List(items.iter().map(|i| push(i, false, nodes)).collect()),
        Value::Object(fields) => Node::Record(
            fields
                .iter()
                .map(|(name, v)| Field {
                    name: name.clone(),
                    node: push(v, false, nodes),
                })
                .collect(),
        ),
    };
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// Wire nodes as JSON: absent is `null`, so is a number that is not finite.
pub(crate) fn from_nodes(nodes: &[Node]) -> Result<Value, String> {
    if nodes.is_empty() {
        return Ok(Value::Null);
    }
    read(nodes, 0, 0)
}

fn read(nodes: &[Node], index: usize, depth: usize) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err(format!("value nested deeper than {MAX_DEPTH}"));
    }
    let child = |at: u32| {
        let at = at as usize;
        if at <= index || at >= nodes.len() {
            return Err(format!("node {index} points to node {at}"));
        }
        read(nodes, at, depth + 1)
    };
    let number = |x: f64| Number::from_f64(x).map_or(Value::Null, Value::Number);
    Ok(match &nodes[index] {
        Node::Absent => Value::Null,
        Node::Number(x) => number(*x),
        Node::Text(t) => Value::String(t.clone()),
        Node::Boolean(b) => Value::Bool(*b),
        Node::Vector(v) => Value::Array(v.iter().map(|x| number(*x)).collect()),
        Node::List(items) => {
            Value::Array(items.iter().map(|i| child(*i)).collect::<Result<_, _>>()?)
        }
        Node::Record(fields) => Value::Object(
            fields
                .iter()
                .map(|f| Ok((f.name.clone(), child(f.node)?)))
                .collect::<Result<Map<_, _>, String>>()?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn values_cross_the_wire_by_kind() {
        let record = json!({"a": [1, "x", true], "b": null, "c": {"d": 2.5}});
        let nodes = to_nodes(&record, ValueType::Record).expect("record");
        // The wire contract represents every number as f64.
        let expected = json!({"a": [1.0, "x", true], "b": null, "c": {"d": 2.5}});
        assert_eq!(from_nodes(&nodes).expect("back"), expected);
        let vector = to_nodes(&json!([1.0, 2.0]), ValueType::Vector).expect("vector");
        assert!(matches!(&vector[0], Node::Vector(v) if v == &[1.0, 2.0]));
        assert!(to_nodes(&json!("x"), ValueType::Number).is_err());
        assert_eq!(
            from_nodes(&[Node::Number(f64::NAN)]).expect("nan"),
            Value::Null
        );
        assert!(
            from_nodes(&[Node::List(vec![0])]).is_err(),
            "a cycle is refused"
        );
    }
}
