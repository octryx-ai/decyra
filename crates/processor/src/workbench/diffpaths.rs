//! Which leaf paths differ between two runs below a root (`nodes`,
//! `response`) — without the volatile values (timings, arrival times), which
//! never count as a change.

use std::collections::BTreeSet;

use serde_json::Value;

/// Globs that always apply: a node's own timings and a top-level `timings`
/// under any root.
const DEFAULT_IGNORES: [&str; 2] = ["nodes.*.timings", "*.timings"];

/// Leaves that carry an arrival or a duration; never a change.
const VOLATILE_LEAVES: [&str; 4] = ["at", "arrival", "receivedAt", "durationMs"];

/// Sorted leaf paths (`nodes.score.value`) at which the values `old` and
/// `new` differ below `root` (`"nodes"`, `"response"`). A path is left out,
/// with everything below it, when it matches a glob of `ignore` or of the
/// defaults, or when its last segment is volatile. `*` in a glob stands for
/// one segment.
pub(super) fn changed_paths(
    root: &str,
    old: &Value,
    new: &Value,
    ignore: &[String],
) -> Vec<String> {
    let mut paths = Vec::new();
    if !ignored(root, ignore) {
        collect(root, Some(old), Some(new), ignore, &mut paths);
    }
    paths.sort();
    paths.dedup();
    paths
}

/// Walks both values; where they are not two objects or two arrays, the path
/// is noted when the values differ. A key or index missing on one side is a
/// difference of its own (not `null`).
fn collect(
    path: &str,
    old: Option<&Value>,
    new: Option<&Value>,
    ignore: &[String],
    out: &mut Vec<String>,
) {
    match (old, new) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
                let child = format!("{path}.{key}");
                if !ignored(&child, ignore) {
                    collect(&child, a.get(key), b.get(key), ignore, out);
                }
            }
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            for index in 0..a.len().max(b.len()) {
                let child = format!("{path}.{index}");
                if !ignored(&child, ignore) {
                    collect(&child, a.get(index), b.get(index), ignore, out);
                }
            }
        }
        _ => {
            if old != new {
                out.push(path.to_owned());
            }
        }
    }
}

/// Whether `path` is volatile: its last segment names an arrival or a
/// duration, or the path matches one of the globs.
fn ignored(path: &str, ignore: &[String]) -> bool {
    let leaf = path.rsplit('.').next().unwrap_or(path);
    VOLATILE_LEAVES.contains(&leaf)
        || DEFAULT_IGNORES
            .iter()
            .copied()
            .chain(ignore.iter().map(String::as_str))
            .any(|glob| matches(glob, path))
}

/// A glob over the segments of a path: `*` stands for any one of them.
fn matches(glob: &str, path: &str) -> bool {
    let pattern: Vec<&str> = glob.split('.').collect();
    let segments: Vec<&str> = path.split('.').collect();
    pattern.len() == segments.len()
        && pattern
            .iter()
            .zip(&segments)
            .all(|(p, s)| *p == "*" || p == s)
}
