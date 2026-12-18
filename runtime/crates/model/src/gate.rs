//! Strict YAML gate: every YAML file passes it before it is typed.
//!
//! Ported from the old decyra (`crates/pipeline-authoring/src/strict_yaml.rs`
//! and `limits.rs`, ADR 0018/0063; same owner, reused under Apache-2.0).
//! Refused: directives, anchors, aliases, tags, merge keys, duplicate and
//! non-scalar keys; bounded: bytes, nodes, depth, children and scalar size.
//! Unlike the old gate a file may hold several documents (the resource
//! model uses them), and scalars keep YAML 1.2 meaning (`no` stays text).
//!
//! The walk also yields the source map: for each document, the position of
//! every key and sequence element by path (`spec.steps[2].lookup.table`).

use std::collections::{BTreeMap, HashSet};

use serde_saphyr::granit_parser::{ErrorKind, Event, Marker, Options, Parser, ScanError};

use crate::diagnostic::{Code, Position};

/// Limits per YAML file.
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_NODES: usize = 2_000_000;
pub const MAX_DEPTH: usize = 64;
pub const MAX_CHILDREN: usize = 200_000;
pub const MAX_SCALAR_BYTES: usize = 4 * 1024 * 1024;

/// Positions by path, one map per document of a file.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    documents: Vec<BTreeMap<String, Position>>,
}

impl SourceMap {
    /// Where `path` (e.g. `spec.nodes[3].type`) is declared in `document`;
    /// otherwise its nearest declared parent.
    pub fn position(&self, document: usize, path: &str) -> Option<Position> {
        let map = self.documents.get(document)?;
        let mut path = path;
        loop {
            if let Some(found) = map.get(path) {
                return Some(*found);
            }
            let cut = path.rfind(['.', '['])?;
            path = &path[..cut];
        }
    }

    /// Whether a document of the file has `key` at its top.
    pub fn has_top_level(&self, key: &str) -> bool {
        self.documents.iter().any(|d| d.contains_key(key))
    }
}

/// A file the gate refuses: why and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: Code,
    pub message: String,
    pub position: Option<Position>,
}

/// Checks `text` and maps its positions.
pub fn check(text: &str) -> Result<SourceMap, Refusal> {
    if text.len() > MAX_FILE_BYTES {
        let message = format!(
            "expected at most {MAX_FILE_BYTES} bytes, found {}",
            text.len()
        );
        return Err(refuse(Code::YamlLimit, message, None));
    }
    let mut options = Options::default();
    options.disallow_directives = true;
    let mut walk = Walk::default();
    for item in Parser::new_from_str_with_options(text, options) {
        let (event, span) = item.map_err(|e| scan_error(&e))?;
        walk.accept(event, span.start)?;
    }
    Ok(walk.map)
}

enum Frame {
    Sequence {
        path: String,
        index: usize,
    },
    Mapping {
        path: String,
        keys: HashSet<String>,
        key: Option<String>,
    },
}

#[derive(Default)]
struct Walk {
    frames: Vec<Frame>,
    nodes: usize,
    map: SourceMap,
}

impl Walk {
    fn accept(&mut self, event: Event, at: Marker) -> Result<(), Refusal> {
        match event {
            Event::DocumentStart(..) => self.map.documents.push(BTreeMap::new()),
            Event::Alias(_) => {
                return Err(refuse(
                    Code::YamlAlias,
                    "aliases are not allowed",
                    Some(pos(at)),
                ));
            }
            Event::Scalar(text, _, anchor, tag) => {
                no_metadata(anchor, tag.is_some(), at)?;
                if text.len() > MAX_SCALAR_BYTES {
                    let message = format!("expected a scalar of at most {MAX_SCALAR_BYTES} bytes");
                    return Err(refuse(Code::YamlLimit, message, Some(pos(at))));
                }
                self.node(Some(&text), at)?;
            }
            Event::SequenceStart(_, anchor, tag) => {
                no_metadata(anchor, tag.is_some(), at)?;
                let path = self.node(None, at)?;
                self.push(Frame::Sequence { path, index: 0 }, at)?;
            }
            Event::MappingStart(_, anchor, tag) => {
                no_metadata(anchor, tag.is_some(), at)?;
                let path = self.node(None, at)?;
                let (keys, key) = (HashSet::new(), None);
                self.push(Frame::Mapping { path, keys, key }, at)?;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                self.frames.pop();
            }
            _ => {}
        }
        Ok(())
    }

    /// Counts a node and returns its path; a mapping key is recorded and
    /// returns an empty path (it is not a value).
    fn node(&mut self, scalar: Option<&str>, at: Marker) -> Result<String, Refusal> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            let message = format!("expected at most {MAX_NODES} nodes in a file");
            return Err(refuse(Code::YamlLimit, message, Some(pos(at))));
        }
        let document = self.map.documents.last_mut();
        let Some(frame) = self.frames.last_mut() else {
            return Ok(String::new());
        };
        let (path, recorded) = match frame {
            Frame::Sequence { path, index } => {
                let path = format!("{path}[{index}]");
                *index += 1;
                children(*index, at)?;
                (path, true)
            }
            Frame::Mapping { path, keys, key } => {
                if let Some(key) = key.take() {
                    (join(path, &key), false)
                } else {
                    let new = mapping_key(scalar, keys, at)?;
                    children(keys.len(), at)?;
                    let joined = join(path, &new);
                    *key = Some(new);
                    (joined, true)
                }
            }
        };
        if recorded && let Some(document) = document {
            document.entry(path.clone()).or_insert(Position {
                line: at.line(),
                column: at.col() + 1,
            });
        }
        Ok(path)
    }

    fn push(&mut self, frame: Frame, at: Marker) -> Result<(), Refusal> {
        if self.frames.len() >= MAX_DEPTH {
            let message = format!("expected at most {MAX_DEPTH} levels of nesting");
            return Err(refuse(Code::YamlLimit, message, Some(pos(at))));
        }
        self.frames.push(frame);
        Ok(())
    }
}

/// A new key: a scalar, not `<<`, not seen before in this mapping.
fn mapping_key(
    scalar: Option<&str>,
    keys: &mut HashSet<String>,
    at: Marker,
) -> Result<String, Refusal> {
    let Some(key) = scalar else {
        let message = "expected a scalar key, found a sequence or mapping";
        return Err(refuse(Code::YamlKey, message, Some(pos(at))));
    };
    if key == "<<" {
        return Err(refuse(
            Code::YamlMergeKey,
            "merge keys are not allowed",
            Some(pos(at)),
        ));
    }
    if !keys.insert(key.to_owned()) {
        let message = format!("key '{key}' appears twice in this mapping");
        return Err(refuse(Code::YamlDuplicateKey, message, Some(pos(at))));
    }
    Ok(key.to_owned())
}

fn children(count: usize, at: Marker) -> Result<(), Refusal> {
    if count > MAX_CHILDREN {
        let message = format!("expected at most {MAX_CHILDREN} entries in one collection");
        return Err(refuse(Code::YamlLimit, message, Some(pos(at))));
    }
    Ok(())
}

fn no_metadata(anchor: usize, tagged: bool, at: Marker) -> Result<(), Refusal> {
    if anchor != 0 {
        return Err(refuse(
            Code::YamlAnchor,
            "anchors are not allowed",
            Some(pos(at)),
        ));
    }
    if tagged {
        return Err(refuse(Code::YamlTag, "tags are not allowed", Some(pos(at))));
    }
    Ok(())
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn scan_error(error: &ScanError) -> Refusal {
    let code = match error.kind() {
        ErrorKind::DirectiveDisallowed => Code::YamlDirective,
        _ => Code::Yaml,
    };
    refuse(code, error.info(), Some(pos(*error.marker())))
}

fn pos(at: Marker) -> Position {
    Position {
        line: at.line().max(1),
        column: at.col() + 1,
    }
}

fn refuse(code: Code, message: impl Into<String>, position: Option<Position>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
        position,
    }
}
