//! One classifier compiled: exact values in hash maps (as written and
//! lowercased), ranges as disjoint pieces, wildcard patterns in table
//! order, and the target value of every entry made once.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use rustc_hash::FxHashMap;
use serde_json::Value;

use super::config::{Classifier, Entry, Overlap, Precedence, Target, Wildcards};
use super::glob::Pattern;
use super::ranges::{self, Range, Ranges};
use super::wild::Wild;
use crate::forms::{NonNumber, NumberText};

#[derive(Debug)]
pub struct Table {
    exact: FxHashMap<Box<str>, u32>,
    exact_lower: FxHashMap<Box<str>, u32>,
    ranges: Ranges,
    wild: Wild,
    precedence: Precedence,
    /// The value of each entry.
    targets: Vec<Dynamic>,
    default: Dynamic,
    /// Whether any entry ignores case (only then is the input lowercased).
    lower: bool,
    /// How the input reads as text and as a number.
    pub number_text: NumberText,
    pub non_number: NonNumber,
}

impl Table {
    pub fn new(c: &Classifier) -> Result<Self, String> {
        let mut table = Self {
            exact: FxHashMap::default(),
            exact_lower: FxHashMap::default(),
            ranges: Ranges::default(),
            wild: Wild::default(),
            precedence: c.precedence,
            targets: Vec::with_capacity(c.entries.len()),
            default: c
                .default
                .as_ref()
                .map_or(Ok(Dynamic::UNIT), |d| target(c, d))?,
            lower: c.entries.iter().any(|e| e.ignore_case),
            number_text: c.number_text,
            non_number: c.non_number,
        };
        let mut found = Vec::new();
        for (i, entry) in c.entries.iter().enumerate() {
            let at = |e: String| format!("entry {i}: {e}");
            let i = u32::try_from(i).map_err(|_| "too many entries")?;
            table.targets.push(target(c, &entry.to).map_err(at)?);
            let empty = [String::new()];
            let values = if entry.values.is_empty() {
                &empty[..]
            } else {
                &entry.values
            };
            for value in values {
                match ranges::parse(value).filter(|_| c.numeric_ranges) {
                    Some((lo, hi)) => found.push(Range { lo, hi, entry: i }),
                    None => table.value_of(c, entry, i, value)?,
                }
            }
        }
        table.ranges = Ranges::new(found, c.overlap)?;
        Ok(table)
    }

    /// A value that is no range: a pattern or an exact value.
    fn value_of(
        &mut self,
        c: &Classifier,
        entry: &Entry,
        i: u32,
        value: &str,
    ) -> Result<(), String> {
        let value = if entry.ignore_case {
            lowercase(value)
        } else {
            value.to_owned()
        };
        if entry.wildcards.in_text(&value) {
            let pattern = Pattern::new(&value, entry.wildcards == Wildcards::Glob);
            self.wild.add(pattern, i, entry.ignore_case);
            Ok(())
        } else {
            self.exact_value(c, value, i, entry.ignore_case)
        }
    }

    fn exact_value(
        &mut self,
        c: &Classifier,
        value: String,
        i: u32,
        lower: bool,
    ) -> Result<(), String> {
        let map = if lower {
            &mut self.exact_lower
        } else {
            &mut self.exact
        };
        match map.get(value.as_str()) {
            None => {
                map.insert(value.into(), i);
            }
            Some(&first) if c.overlap == Overlap::Error && first != i => {
                let (a, b) = (&c.entries[first as usize].to, &c.entries[i as usize].to);
                if a != b {
                    return Err(format!(
                        "entries {first} and {i}: value '{value}' has two targets"
                    ));
                }
            }
            Some(_) => {}
        }
        Ok(())
    }

    /// Whether the input must be lowercased for this table.
    pub fn needs_lower(&self) -> bool {
        self.lower
    }

    /// The value for an input: its text, the text lowercased (when
    /// `needs_lower`) and its number (NaN when it is none).
    pub fn value(&self, text: &str, lower: &str, number: f64) -> Dynamic {
        self.entry(text, lower, number).map_or_else(
            || self.default.clone(),
            |e| self.targets[e as usize].clone(),
        )
    }

    /// The entry that gives the value (none: the default).
    pub(super) fn entry(&self, text: &str, lower: &str, number: f64) -> Option<u32> {
        let exact = self.exact.get(text).copied();
        let exact = earliest(
            exact,
            self.lower
                .then(|| self.exact_lower.get(lower).copied())
                .flatten(),
        );
        let range = || self.ranges.find(number);
        match self.precedence {
            Precedence::Table => {
                let first = earliest(exact, range());
                earliest(first, self.wildcard(text, lower, first))
            }
            Precedence::ExactFirst => exact.or_else(|| {
                let range = range();
                earliest(range, self.wildcard(text, lower, range))
            }),
            Precedence::Kinds => exact
                .or_else(range)
                .or_else(|| self.wildcard(text, lower, None)),
        }
    }

    /// The first wildcard entry that matches and comes before `before`.
    fn wildcard(&self, text: &str, lower: &str, before: Option<u32>) -> Option<u32> {
        self.wild.find(text, lower, before)
    }
}

/// Lowercase as Python's `str.lower()`, as the input is lowercased.
pub fn lowercase(text: &str) -> String {
    text.to_lowercase()
}

/// `text` lowercased onto `buf`, as Python's `str.lower()`: the full
/// Unicode mapping with the final sigma (`ΑΣ` is `ας`); ASCII without
/// allocating.
pub fn lowercase_into(text: &str, buf: &mut String) {
    if text.is_ascii() {
        buf.extend(text.bytes().map(|b| char::from(b.to_ascii_lowercase())));
    } else {
        buf.push_str(&text.to_lowercase());
    }
}

fn earliest(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        _ => a.or(b),
    }
}

/// The value an entry's `to` (or the default) gives for the target kind.
fn target(c: &Classifier, to: &Value) -> Result<Dynamic, String> {
    let categories = c.categories.as_deref().unwrap_or_default();
    let known = |name: &str| categories.iter().position(|k| k == name);
    match (c.target, to) {
        (Target::Name, Value::String(name)) => {
            if c.categories.is_some() && known(name).is_none() {
                return Err(format!("'{name}' is not one of `categories`"));
            }
            Ok(name.as_str().into())
        }
        (Target::Index, Value::String(name)) => known(name)
            .map(|k| Dynamic::from_int(i64::try_from(k).unwrap_or(i64::MAX)))
            .ok_or_else(|| format!("'{name}' is not one of `categories`")),
        (Target::Index, Value::Number(n)) => (n.as_u64())
            .filter(|&k| usize::try_from(k).is_ok_and(|k| k < categories.len()))
            .map(|k| Dynamic::from_int(i64::try_from(k).unwrap_or(i64::MAX)))
            .ok_or_else(|| format!("{n} is no index of `categories`")),
        (Target::Number, Value::Number(n)) => n
            .as_f64()
            .map(Dynamic::from_float)
            .ok_or("not a number".into()),
        (Target::Number, Value::String(s)) => (s.trim().parse::<f64>())
            .map(Dynamic::from_float)
            .map_err(|_| format!("'{s}' is not a number")),
        (kind, other) => Err(format!("{other} is no target for `{kind:?}`")),
    }
}
