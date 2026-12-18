//! The nodes of a stream model as a tree: what a list of them reads and
//! writes, and how many compiled steps they stand for.

use std::collections::BTreeSet;

use serde_json::Value;

/// Reads and writes of a list of nodes: what they read that none of them
/// wrote before.
pub(crate) fn derived(nodes: &[Value]) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut reads, mut writes) = (BTreeSet::new(), BTreeSet::new());
    let texts = |v: &Value, key: &str| -> Vec<String> {
        (v.get(key).and_then(Value::as_array).into_iter().flatten())
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    };
    for node in nodes.iter().flat_map(flatten) {
        reads.extend(
            texts(node, "reads")
                .into_iter()
                .filter(|r| !writes.contains(r)),
        );
        writes.extend(texts(node, "writes"));
    }
    (reads, writes)
}

/// A node and, for branches, conditions and switches, the nodes inside.
fn flatten(node: &Value) -> Vec<&Value> {
    let inner = |key: &str| {
        node.get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let lanes = inner("lanes").filter_map(Value::as_array).flatten();
    let cases = inner("cases")
        .filter_map(|c| c.get("processors")?.as_array())
        .flatten();
    let nested: Vec<&Value> = lanes
        .chain(inner("then"))
        .chain(inner("else"))
        .chain(cases)
        .collect();
    if nested.is_empty() {
        vec![node]
    } else {
        nested.into_iter().flat_map(flatten).collect()
    }
}

/// Compiled steps below a list of nodes.
pub(crate) fn count(nodes: &[Value]) -> usize {
    (nodes.iter().flat_map(flatten))
        .map(|n| match n.get("children").and_then(Value::as_array) {
            Some(children) => count(children),
            None => usize::from(n.get("kind").and_then(Value::as_str) == Some("step")),
        })
        .sum()
}

/// The profiles the steps below a list of nodes touch, each with its step.
pub(crate) fn profiles(nodes: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for node in nodes.iter().flat_map(flatten) {
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            out.extend(profiles(children));
            continue;
        }
        let list = node.get("profiles").and_then(Value::as_array);
        for profile in list.into_iter().flatten() {
            let mut profile = profile.clone();
            profile["step"] = node["name"].clone();
            out.push(profile);
        }
    }
    out
}

/// Every node with its phase: its own `section`, else the one of the node
/// around it (`null` when none says one).
pub(crate) fn sections(mut nodes: Vec<Value>) -> Vec<Value> {
    for node in &mut nodes {
        inherit(node, &Value::Null);
    }
    nodes
}

/// The children of a resource with its own `section` where they say none.
pub(crate) fn within(mut nodes: Vec<Value>, section: Option<&String>) -> Vec<Value> {
    if let Some(section) = section {
        let section = Value::String(section.clone());
        for node in &mut nodes {
            inherit(node, &section);
        }
    }
    nodes
}

fn inherit(node: &mut Value, outer: &Value) {
    let own = match node.get("section") {
        Some(Value::String(_)) => node["section"].clone(),
        _ => outer.clone(),
    };
    node["section"] = own.clone();
    for key in ["children", "then", "else"] {
        if let Some(list) = node.get_mut(key).and_then(Value::as_array_mut) {
            for node in list {
                inherit(node, &own);
            }
        }
    }
    for lane in node
        .get_mut("lanes")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        lane.as_array_mut()
            .into_iter()
            .flatten()
            .for_each(|n| inherit(n, &own));
    }
    for case in node
        .get_mut("cases")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let list = case.get_mut("processors").and_then(Value::as_array_mut);
        list.into_iter().flatten().for_each(|n| inherit(n, &own));
    }
}
