//! A record held as one local per field: the state of a `REDUCE` whose
//! state is a record literal (`lambda/state.rs`). `acc.x` reads the local
//! of `x`; reading the record as a whole marks it, and the fold then
//! keeps the record instead. Also: set names that only ever hold a record
//! the set builds, so `GET(name, "field")` may index them in place.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::Translator;
use crate::registry::Ty;

/// One field held as a local: its name, Rhai variable, static type and
/// whether it is always a float.
#[derive(Clone)]
pub struct Field {
    pub name: String,
    pub var: String,
    pub ty: Ty,
    pub float: bool,
}

pub struct Record {
    /// The local it belongs to, by position.
    pub at: usize,
    fields: BTreeMap<String, Field>,
    /// Read whole or by a field it does not have.
    whole: bool,
}

impl Translator<'_> {
    /// Makes the local bound last hold `fields`; its position, to ask
    /// [`Translator::read_whole`] later.
    pub fn hold_fields(&mut self, fields: &[Field]) -> usize {
        let at = self.locals.len() - 1;
        self.records.push(Record {
            at,
            fields: (fields.iter())
                .map(|f| (f.name.clone(), f.clone()))
                .collect(),
            whole: false,
        });
        at
    }

    /// Whether the record local at `at` was read other than by a field
    /// it holds.
    pub fn read_whole(&self, at: usize) -> bool {
        self.records.iter().any(|r| r.at == at && r.whole)
    }

    /// Marks the local `name` as holding only records the set builds
    /// (`#{…}`) or blank.
    pub fn hold_map(&mut self, name: &str) {
        if let Some(at) = self.locals.iter().rposition(|l| l.0 == name) {
            self.maps.push(at);
        }
    }

    /// Whether `name` is a local marked by [`Translator::hold_map`].
    pub fn holds_map(&self, name: &str) -> bool {
        let at = self.locals.iter().rposition(|l| l.0 == name);
        at.is_some_and(|at| self.maps.contains(&at))
    }

    /// The Rhai of `segments` when they start at the record local `at`,
    /// with the type of a field read as it is.
    pub(super) fn field(&mut self, at: usize, segments: &[String]) -> Option<(String, Ty, bool)> {
        let record = self.records.iter_mut().rev().find(|r| r.at == at)?;
        let Some(field) = segments.get(1).and_then(|f| record.fields.get(f)) else {
            record.whole = true;
            return Some(("()".into(), Ty::Any, false));
        };
        if segments.len() == 2 {
            return Some((field.var.clone(), field.ty, field.float));
        }
        let mut rhai = field.var.clone();
        for name in &segments[2..] {
            let _ = write!(rhai, "?[\"{name}\"]");
        }
        Some((rhai, Ty::Any, false))
    }
}
