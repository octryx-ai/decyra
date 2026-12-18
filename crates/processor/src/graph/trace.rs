//! Where a field of a step's value was written: a `map` step passes the
//! fields of the maps it starts from and merges, so a field read from a
//! stream map is traced back to the step that wrote it.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use super::fields::{Record, Source, Step, Writer};

/// Tracing over the steps of one pipeline, remembered as it goes.
pub(crate) struct Trace<'a> {
    by_name: HashMap<&'a str, &'a Step>,
    fields: RefCell<HashMap<String, (BTreeSet<String>, bool)>>,
    writers: RefCell<HashMap<(String, String), Vec<Writer>>>,
}

impl<'a> Trace<'a> {
    pub fn new(steps: &'a [Step]) -> Self {
        let by_name = steps.iter().map(|s| (s.name.as_str(), s)).collect();
        Self {
            by_name,
            fields: RefCell::default(),
            writers: RefCell::default(),
        }
    }

    /// The fields a step's value is known to hold, and whether it may hold
    /// others (the input, a block's value, a path into a map).
    pub fn fields(&self, step: &str) -> (BTreeSet<String>, bool) {
        if let Some(known) = self.fields.borrow().get(step) {
            return known.clone();
        }
        let found = match self.by_name.get(step) {
            Some(Step {
                outputs: Some(outputs),
                ..
            }) => (outputs.clone(), false),
            Some(Step {
                record: Some(record),
                ..
            }) => self.record_fields(record),
            _ => (BTreeSet::new(), true),
        };
        self.fields
            .borrow_mut()
            .insert(step.to_owned(), found.clone());
        found
    }

    fn source_fields(&self, source: &Source) -> (BTreeSet<String>, bool) {
        match source.path {
            Some(_) => (BTreeSet::new(), true),
            None => self.fields(&source.step),
        }
    }

    fn record_fields(&self, r: &Record) -> (BTreeSet<String>, bool) {
        let (mut fields, mut open) = (BTreeSet::new(), false);
        for source in r.from.iter().chain(&r.merge) {
            let (known, more) = self.source_fields(source);
            fields.extend(known);
            open |= more;
        }
        if let Some(keep) = &r.keep {
            fields.retain(|f| keep.contains(f));
            open = false;
        }
        fields.extend(r.copy.keys().cloned());
        for (new, old) in &r.rename {
            fields.remove(old);
            fields.insert(new.clone());
        }
        fields.extend(r.set.iter().chain(&r.default).cloned());
        fields.retain(|f| !r.drop.contains(f));
        (fields, open)
    }

    /// Who wrote `field` of `step`'s value.
    pub fn writers(&self, step: &str, field: &str) -> Vec<Writer> {
        let key = (step.to_owned(), field.to_owned());
        if let Some(found) = self.writers.borrow().get(&key) {
            return found.clone();
        }
        let found = match self.by_name.get(step) {
            Some(Step {
                record: Some(record),
                ..
            }) => self.record_writers(step, record, field),
            Some(Step {
                outputs: Some(outputs),
                ..
            }) if !outputs.contains(field) => Vec::new(),
            _ => vec![Writer {
                step: step.to_owned(),
                field: field.to_owned(),
                possible: false,
            }],
        };
        self.writers.borrow_mut().insert(key, found.clone());
        found
    }

    fn source_writers(&self, source: &Source, field: &str) -> Vec<Writer> {
        match &source.path {
            Some(path) => vec![Writer {
                step: source.step.clone(),
                field: format!("{path}.{field}"),
                possible: false,
            }],
            None => self.writers(&source.step, field),
        }
    }

    fn record_writers(&self, step: &str, r: &Record, field: &str) -> Vec<Writer> {
        let own = || Writer {
            step: step.to_owned(),
            field: field.to_owned(),
            possible: false,
        };
        if r.drop.contains(field) {
            return Vec::new();
        }
        if r.set.contains(field) {
            return vec![own()];
        }
        let mut out = Vec::new();
        if r.default.contains(field) {
            out.push(own());
        }
        if r.rename.values().any(|old| old == field) && !r.rename.contains_key(field) {
            return out;
        }
        let merged =
            (r.rename.get(field).or_else(|| r.copy.get(field))).map_or(field, String::as_str);
        if r.keep.as_ref().is_some_and(|k| !k.contains(merged)) {
            return out;
        }
        out.extend(self.merged_writers(r, merged));
        out
    }

    /// Who wrote `field` of the map `r` starts from with its merges laid
    /// over it: the last merge that has it, those that may have it, `from`.
    fn merged_writers(&self, r: &Record, field: &str) -> Vec<Writer> {
        let mut out = Vec::new();
        for source in r.merge.iter().rev() {
            let (known, open) = self.source_fields(source);
            if known.contains(field) {
                out.extend(self.source_writers(source, field));
                return out;
            }
            if open {
                let maybe = self.source_writers(source, field);
                out.extend(maybe.into_iter().map(|w| Writer {
                    possible: true,
                    ..w
                }));
            }
        }
        for source in &r.from {
            out.extend(self.source_writers(source, field));
        }
        out
    }

    /// Who wrote anything of `step`'s value (a read of the whole value).
    pub fn all_writers(&self, step: &str) -> Vec<Writer> {
        let mut out: BTreeSet<Writer> = BTreeSet::new();
        let mut seen = BTreeSet::new();
        self.collect_all(step, &mut out, &mut seen);
        out.into_iter().collect()
    }

    fn collect_all(&self, step: &str, out: &mut BTreeSet<Writer>, seen: &mut BTreeSet<String>) {
        if !seen.insert(step.to_owned()) {
            return;
        }
        let Some(Step {
            record: Some(record),
            ..
        }) = self.by_name.get(step)
        else {
            out.insert(Writer {
                step: step.to_owned(),
                field: "*".into(),
                possible: false,
            });
            return;
        };
        let (fields, _) = self.fields(step);
        for field in &fields {
            out.extend(self.writers(step, field));
        }
        for source in record.from.iter().chain(&record.merge) {
            if self.source_fields(source).1 {
                self.collect_all(&source.step, out, seen);
            }
        }
    }
}
