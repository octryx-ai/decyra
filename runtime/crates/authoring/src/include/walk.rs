//! The walk over a document that replaces each `include` by its content.
//! `include` names one file or a list of files, joined in order: mappings
//! by their keys (a key twice is a problem), lists by their items.

use std::collections::BTreeMap;

use decyra_model::Code;
use serde_json::{Map, Value};

use super::{Expander, Inc, Origin, files, lone};
use crate::source::Src;

/// `out.key`, as `At` writes paths.
fn key(out: &str, key: &str) -> String {
    if out.is_empty() {
        key.to_owned()
    } else {
        format!("{out}.{key}")
    }
}

/// What the included files make so far.
enum Joined {
    None,
    List(Vec<Value>),
    /// The keys, with where each is written.
    Map(Map<String, Value>, BTreeMap<String, Src>),
}

impl Expander<'_, '_> {
    pub(super) fn value(&mut self, value: &Value, at: &Origin, out: &str) -> Value {
        match value {
            Value::Object(map) => match map.get("include").and_then(files) {
                Some(names) => self.included(map, &names, at, out),
                None => Value::Object(self.entries(map, at, out)),
            },
            Value::Array(items) => {
                let mut done: Vec<Value> = Vec::with_capacity(items.len());
                self.fill(&mut done, items, at, out, true);
                Value::Array(done)
            }
            other => other.clone(),
        }
    }

    /// A mapping with `include`: the included content, joined with the
    /// other keys of the mapping when it has any.
    fn included(
        &mut self,
        map: &Map<String, Value>,
        names: &[Inc<'_>],
        at: &Origin,
        out: &str,
    ) -> Value {
        let mut own = map.clone();
        own.remove("include");
        let mut joined = if own.is_empty() {
            Joined::None
        } else {
            let seen: BTreeMap<String, Src> = (own.keys())
                .map(|k| (k.clone(), self.src(&at.key(k))))
                .collect();
            Joined::Map(self.entries(&own, at, out), seen)
        };
        self.add(&mut joined, names, at, out);
        match joined {
            Joined::None => Value::Null,
            Joined::List(items) => Value::Array(items),
            Joined::Map(map, _) => Value::Object(map),
        }
    }

    fn entries(&mut self, map: &Map<String, Value>, at: &Origin, out: &str) -> Map<String, Value> {
        (map.iter())
            .map(|(k, v)| (k.clone(), self.value(v, &at.key(k), &key(out, k))))
            .collect()
    }

    /// Adds `items` (written at `at`) to `done`, splicing the lists of
    /// `- include: …` items, also inside a spliced list; `own` when
    /// `items` is the list itself.
    fn fill(&mut self, done: &mut Vec<Value>, items: &[Value], at: &Origin, out: &str, own: bool) {
        for (i, item) in items.iter().enumerate() {
            let here = at.index(i);
            let Some(names) = lone(item) else {
                let path = format!("{out}[{}]", done.len());
                if !own || done.len() != i {
                    self.links.insert(path.clone(), here.clone());
                }
                done.push(self.value(item, &here, &path));
                continue;
            };
            let mut joined = Joined::List(std::mem::take(done));
            self.add(&mut joined, &names, &here, out);
            if let Joined::List(items) = joined {
                *done = items;
            }
        }
    }

    /// Adds the content of each file `include` at `at` names to `joined`.
    fn add(&mut self, joined: &mut Joined, names: &[Inc<'_>], at: &Origin, out: &str) {
        for Inc { file, index, with } in names {
            let place = at.key("include");
            let place = index.map_or_else(|| place.clone(), |i| place.index(i));
            let Some((inner, value)) = self.loaded(file, *with, &place, out) else {
                continue;
            };
            if matches!(joined, Joined::None) {
                match &value {
                    Value::Array(_) => *joined = Joined::List(Vec::new()),
                    Value::Object(_) => *joined = Joined::Map(Map::new(), BTreeMap::new()),
                    _ => {}
                }
            }
            match (&mut *joined, value) {
                (Joined::List(done), Value::Array(items)) => {
                    self.fill(done, &items, &inner, out, false);
                }
                (Joined::Map(map, seen), Value::Object(added)) => {
                    self.keys(map, seen, &added, &inner, out);
                }
                (joined, _) => {
                    let want = match joined {
                        Joined::List(_) => "a list",
                        Joined::Map(..) => "a mapping",
                        Joined::None => "a mapping or a list",
                    };
                    let message = format!("include '{file}': expected {want} in the file");
                    self.p
                        .push(self.src(&inner).problem(Code::Authoring, message));
                }
            }
            self.stack.pop();
        }
    }

    /// The file, with its `with` values filled in. They belong to the
    /// including file: their own includes resolve there, before the
    /// included file is on the stack.
    fn loaded(
        &mut self,
        file: &str,
        with: Option<&Map<String, Value>>,
        place: &Origin,
        out: &str,
    ) -> Option<(Origin, Value)> {
        let given = with.map(|w| self.value(&Value::Object(w.clone()), &place.key("with"), out));
        let given = match given {
            None => None,
            Some(Value::Object(map)) => Some(map),
            Some(_) => {
                let message = format!("include '{file}': `with` is a mapping of names to values");
                self.p
                    .push(self.src(place).problem(Code::Authoring, message));
                return None;
            }
        };
        let (inner, mut value) = self.load(file, place)?;
        if let Some(given) = &given {
            for problem in super::with::fill(&mut value, given) {
                let message = format!("include '{file}': {problem}");
                self.p
                    .push(self.src(place).problem(Code::Authoring, message));
            }
        }
        Some((inner, value))
    }

    /// The keys of an included mapping join `map`; a key already there is
    /// a problem naming both places.
    fn keys(
        &mut self,
        map: &mut Map<String, Value>,
        seen: &mut BTreeMap<String, Src>,
        added: &Map<String, Value>,
        inner: &Origin,
        out: &str,
    ) {
        let names = added.get("include").and_then(files);
        if let Some(names) = &names {
            // The file's own `include` beside its keys, relative to it.
            let mut joined = Joined::Map(std::mem::take(map), std::mem::take(seen));
            self.add(&mut joined, names, inner, out);
            if let Joined::Map(m, s) = joined {
                *map = m;
                *seen = s;
            }
        }
        let expanded = names.is_some();
        for (k, v) in added
            .iter()
            .filter(|(k, _)| !(expanded && k.as_str() == "include"))
        {
            let there = inner.key(k);
            if let Some(first) = seen.get(k) {
                let (file, line, ..) = first.shown();
                let message = format!("key '{k}' is also written at {file}:{line}");
                self.p
                    .push(self.src(&there).problem(Code::Duplicate, message));
                continue;
            }
            seen.insert(k.clone(), self.src(&there));
            let path = key(out, k);
            self.links.insert(path.clone(), there.clone());
            let value = self.value(v, &there, &path);
            map.insert(k.clone(), value);
        }
    }
}
