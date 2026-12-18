//! Where each step of a simulation was written: a compiler (the project
//! form) puts `authoredAt` on the steps it writes, and the simulation
//! returns it for every step it reports, so a replay maps values to the
//! place of the step in the author's files.

use decyra_model::pipeline::Node;
use serde_json::{Map, Value, json};

/// `(sources, places)` of the steps in `reported` (node id → anything):
/// `sources` maps a node to its `authoredAt` as written, `places` to
/// `{file, line, column, stream, resources}` read from it.
pub(super) fn of(nodes: &[Node], reported: &Map<String, Value>) -> (Value, Value) {
    let mut sources = Map::new();
    let mut places = Map::new();
    let authored = nodes
        .iter()
        .filter(|n| reported.contains_key(&n.id))
        .filter_map(|n| Some((n, n.authored_at.as_deref()?)));
    for (node, at) in authored {
        sources.insert(node.id.clone(), json!(at));
        if let Some(place) = place(at) {
            places.insert(node.id.clone(), place);
        }
    }
    (Value::Object(sources), Value::Object(places))
}

/// `<file>:<line>:<column> <stream>/<resource@version>/…` as an object;
/// `None` for text of another form.
pub(crate) fn place(at: &str) -> Option<Value> {
    let (location, trail) = at.split_once(' ')?;
    let mut parts = location.rsplitn(3, ':');
    let column: usize = parts.next()?.parse().ok()?;
    let line: usize = parts.next()?.parse().ok()?;
    let file = parts.next()?;
    let mut trail = trail.split('/');
    let stream = trail.next()?;
    let resources: Vec<&str> = trail.collect();
    Some(
        json!({"file": file, "line": line, "column": column, "stream": stream, "resources": resources}),
    )
}

#[cfg(test)]
mod tests {
    use super::place;
    use serde_json::json;

    #[test]
    fn a_place_is_read_from_authored_at() {
        assert_eq!(
            place("library/pay.yaml:40:9 authorize/features@1/geo@2"),
            Some(json!({"file": "library/pay.yaml", "line": 40, "column": 9,
                        "stream": "authorize", "resources": ["features@1", "geo@2"]}))
        );
        assert_eq!(
            place("streams/a.yaml:3:7 a"),
            Some(
                json!({"file": "streams/a.yaml", "line": 3, "column": 7, "stream": "a", "resources": []})
            )
        );
        assert_eq!(place("written by hand"), None);
    }
}
