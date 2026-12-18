//! `bind`: step names the formulas of one step read under another name, so
//! one formula set serves several steps that read different steps
//! (`bind: {request_in: card_in}` reads `card_in.amount` for
//! `request_in.amount`). Only the step a path starts at is renamed — never a
//! field, a list or a name the set assigns itself.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Bind {
    names: BTreeMap<String, String>,
    /// The names of `names` a formula read.
    used: BTreeSet<String>,
    /// Bound names that may stay unread (`bindOptional`).
    optional: BTreeSet<String>,
}

impl Bind {
    /// The renames of a step; each name is a step name.
    pub fn new(names: &BTreeMap<String, String>) -> Result<Self, String> {
        for (from, to) in names {
            if let Some(bad) = [from, to].into_iter().find(|n| !is_step_name(n)) {
                return Err(format!(
                    "formula: bind '{from}: {to}': '{bad}' is no step name"
                ));
            }
        }
        Ok(Self {
            names: names.clone(),
            used: BTreeSet::new(),
            optional: BTreeSet::new(),
        })
    }

    /// These bound names may stay unread.
    #[must_use]
    pub fn optional(mut self, names: &[String]) -> Self {
        self.optional.extend(names.iter().cloned());
        self
    }

    /// `nodes.<step>` for a path that starts at step `id`, renamed when
    /// bound. It stays `nodes.<step>`, so the engine checks the dependency
    /// of the name it reads.
    pub fn node(&mut self, id: &str) -> String {
        match self.names.get(id) {
            Some(to) => {
                self.used.insert(id.to_owned());
                format!("nodes.{to}")
            }
            None => format!("nodes.{id}"),
        }
    }

    /// Every bound name is read by a formula.
    pub fn check(&self) -> Result<(), String> {
        let unread = |n: &&String| !self.used.contains(*n) && !self.optional.contains(*n);
        match self.names.keys().find(unread) {
            Some(name) => Err(format!(
                "formula: bind '{name}': no formula of the step reads a step '{name}'"
            )),
            None => Ok(()),
        }
    }
}

/// A name a formula path can start at as a step.
fn is_step_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(name, "event" | "meta" | "nodes")
}
