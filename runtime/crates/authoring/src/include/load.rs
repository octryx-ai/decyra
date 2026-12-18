//! Reading an included file: where it is, whether it may be read, its
//! content by extension, and where a value of it is written.

use decyra_model::gate::SourceMap;
use decyra_model::{Code, Position};
use serde_json::Value;

use super::{Expander, Origin, Part, normal};
use crate::source::{Src, Within, is_yaml};

impl Expander<'_, '_> {
    /// Where `at` is written.
    pub(super) fn src(&self, at: &Origin) -> Src {
        let Some(part) = at.part.map(|i| &self.parts[i]) else {
            return self.doc.plain(&at.path);
        };
        let place = part
            .map
            .position(0, &at.path)
            .unwrap_or(Position { line: 1, column: 1 });
        let outer = at.outer.unwrap_or(place);
        Src {
            file: self.doc.file.clone(),
            line: outer.line,
            column: outer.column,
            within: Some(Box::new(Within {
                file: part.file.clone(),
                line: place.line,
                column: place.column,
                from: at.from.clone(),
            })),
        }
    }

    /// The file an `include` at `at` names, parsed, and where its content
    /// starts; pushed on the stack (the caller pops). `None` with a problem.
    pub(super) fn load(&mut self, file: &str, at: &Origin) -> Option<(Origin, Value)> {
        let here = self.src(at);
        let current = self.stack.last().cloned().unwrap_or_default();
        let base = current.rsplit_once('/').map_or("", |(dir, _)| dir);
        // A file at the solution's root has no folder: no leading `/`.
        let joined = if base.is_empty() {
            file.to_owned()
        } else {
            format!("{base}/{file}")
        };
        let name = normal(&joined).filter(|n| self.inside(n));
        let Some(name) = name.filter(|_| !file.starts_with('/')) else {
            let message = format!("include '{file}': outside the solution and its shared folders");
            self.p.push(here.problem(Code::Authoring, message));
            return None;
        };
        if self.stack.contains(&name) {
            let mut cycle = self.stack.clone();
            cycle.push(name);
            let message = format!("include cycle: {}", cycle.join(" -> "));
            self.p.push(here.problem(Code::Authoring, message));
            return None;
        }
        let (map, value) = self.parse(&name, file, &here)?;
        self.parts.push(Part {
            file: name.clone(),
            map,
        });
        self.included.insert(name.clone());
        self.stack.push(name);
        let (file, line, ..) = here.shown();
        let origin = Origin {
            part: Some(self.parts.len() - 1),
            path: String::new(),
            outer: Some(at.outer.unwrap_or(Position {
                line: here.line,
                column: here.column,
            })),
            from: format!("{file}:{line}"),
        };
        Some((origin, value))
    }

    /// Inside the solution, or inside one of its shared folders.
    fn inside(&self, name: &str) -> bool {
        !(name == ".." || name.starts_with("../"))
            || self.shared.iter().any(|s| name.starts_with(s.as_str()))
    }

    /// The included file `name` by its extension: YAML through the strict
    /// gate, JSON, or CSV (a list of records, see `table`).
    fn parse(&mut self, name: &str, file: &str, here: &Src) -> Option<(SourceMap, Value)> {
        let ext = std::path::Path::new(name)
            .extension()
            .and_then(|e| e.to_str());
        let is = |want: &str| ext.is_some_and(|e| e.eq_ignore_ascii_case(want));
        let (json, csv) = (is("json"), is("csv"));
        if !is_yaml(name) && !json && !csv {
            let message = format!("include '{file}': expected a .yaml, .yml, .json or .csv file");
            self.p.push(here.problem(Code::Authoring, message));
            return None;
        }
        let Ok(text) = std::fs::read_to_string(self.dir.join(name)) else {
            let message = format!("include '{file}': no such file ({name})");
            self.p.push(here.problem(Code::MissingFile, message));
            return None;
        };
        if csv {
            return match super::table::records(&text) {
                Ok(value) => Some((SourceMap::default(), value)),
                Err(e) => {
                    let message = format!("include '{file}': {e}");
                    self.p.push(here.problem(Code::Authoring, message));
                    None
                }
            };
        }
        if json {
            return match serde_json::from_str(&text) {
                Ok(value) => Some((decyra_model::gate::check(&text).unwrap_or_default(), value)),
                Err(e) => {
                    self.p.push(decyra_model::Diagnostic::new(
                        Code::Yaml,
                        name,
                        e.to_string(),
                    ));
                    None
                }
            };
        }
        let doc = crate::source::parse(name, &text, self.p)?;
        Some((doc.map, doc.value))
    }
}
