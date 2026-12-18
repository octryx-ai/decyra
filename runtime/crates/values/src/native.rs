//! Native calculation values. Missing record fields remain distinct from blank values.

pub(crate) mod format;
pub use format::repr;
mod matrix;
mod slots;
pub use slots::{Layout, SlotType, Variables};
pub(crate) mod number;

use serde_json::Value as Json;
use std::sync::Arc;

pub use matrix::{Column, Matrix, ScalarType};
pub use number::{Round, text_number};

/// `DecyraValue` keeps integers and floating-point values distinct until conversion.
#[derive(Clone, Debug)]
pub enum DecyraValue {
    Blank,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(Arc<str>),
    List(Arc<[Self]>),
    Record(Record),
    Matrix(Matrix),
}

/// Record keeps declaration order and indexes names independently of their values.
#[derive(Clone, Debug, Default)]
pub struct Record {
    entries: Arc<Vec<(Arc<str>, DecyraValue)>>,
    slots: Arc<std::collections::HashMap<Arc<str>, usize>>,
}

impl Record {
    pub fn get(&self, key: &str) -> Option<&DecyraValue> {
        self.slots.get(key).map(|i| &self.entries[*i].1)
    }

    pub fn set(&mut self, key: &str, value: DecyraValue) {
        let entries = Arc::make_mut(&mut self.entries);
        if let Some(i) = self.slots.get(key) {
            entries[*i].1 = value;
        } else {
            let key = Arc::<str>::from(key);
            Arc::make_mut(&mut self.slots).insert(key.clone(), entries.len());
            entries.push((key, value));
        }
    }

    /// Computed maps enumerate keys in lexical order. Input records keep their source order.
    #[must_use]
    pub fn sorted(mut self) -> Self {
        if !self.entries.is_sorted_by(|a, b| a.0 <= b.0) {
            let entries = Arc::make_mut(&mut self.entries);
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            let slots = Arc::make_mut(&mut self.slots);
            for (i, (key, _)) in entries.iter().enumerate() {
                slots.insert(key.clone(), i);
            }
        }
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &DecyraValue)> + Clone {
        self.entries.iter().map(|(k, v)| (k.as_ref(), v))
    }
}

impl From<String> for DecyraValue {
    fn from(s: String) -> Self {
        Self::Text(s.into())
    }
}
impl From<&str> for DecyraValue {
    fn from(s: &str) -> Self {
        Self::Text(s.into())
    }
}

impl From<&Json> for DecyraValue {
    fn from(value: &Json) -> Self {
        match value {
            Json::Null => Self::Blank,
            Json::Bool(b) => Self::Bool(*b),
            Json::Number(n) => n
                .as_i64()
                .map_or_else(|| Self::Float(n.as_f64().unwrap_or(f64::NAN)), Self::Int),
            Json::String(s) => Self::from(s.as_str()),
            Json::Array(items) => Self::List(items.iter().map(Self::from).collect()),
            Json::Object(fields) => {
                let mut record = Record::default();
                for (key, value) in fields {
                    record.set(key, Self::from(value));
                }
                Self::Record(record)
            }
        }
    }
}

impl DecyraValue {
    pub fn to_json(&self) -> Json {
        match self {
            Self::Blank => Json::Null,
            Self::Bool(x) => Json::from(*x),
            Self::Int(x) => Json::from(*x),
            Self::Float(x) => Json::from(*x),
            Self::Text(s) => Json::from(s.as_ref()),
            Self::List(xs) => Json::Array(xs.iter().map(Self::to_json).collect()),
            Self::Record(r) => {
                Json::Object(r.iter().map(|(k, v)| (k.to_owned(), v.to_json())).collect())
            }
            Self::Matrix(m) => m.to_json(),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn num(&self) -> f64 {
        match self {
            Self::Bool(b) => f64::from(*b),
            Self::Int(i) => *i as f64,
            Self::Float(x) => *x,
            Self::Text(s) => text_number(s),
            _ => 0.0,
        }
    }

    pub fn text(&self) -> Arc<str> {
        match self {
            Self::Text(s) => s.clone(),
            Self::Bool(b) => if *b { "1" } else { "0" }.into(),
            Self::Int(i) => i.to_string().into(),
            Self::Float(x) => number::float_text(*x).into(),
            _ => "".into(),
        }
    }

    pub fn truth(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Int(i) => *i != 0,
            Self::Float(x) => *x != 0.0,
            Self::Text(s) => !matches!(s.as_ref(), "" | "0" | "false" | "False"),
            _ => false,
        }
    }

    #[allow(clippy::float_cmp)]
    pub fn loose_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(_), _) | (_, Self::Text(_)) => self.text() == other.text(),
            _ => self.num() == other.num(),
        }
    }

    pub fn loose_lt(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a < b,
            _ => self.num() < other.num(),
        }
    }

    #[must_use]
    pub fn loose_add(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => Self::Text(format!("{a}{b}").into()),
            _ => Self::Float(self.num() + other.num()),
        }
    }

    pub fn int_in(&self, lo: f64, hi: f64, round: Round) -> f64 {
        let x = round.apply(self.num());
        if x < lo {
            lo
        } else if x > hi {
            hi
        } else {
            x
        }
    }

    pub fn num_in(&self, lo: Option<f64>, hi: Option<f64>) -> f64 {
        let x = self.num();
        let x = lo.filter(|l| x < *l).unwrap_or(x);
        hi.filter(|h| x > *h).unwrap_or(x)
    }

    #[allow(clippy::cast_possible_truncation)]
    #[must_use]
    pub fn category(&self, names: &[Arc<str>], default: &Self) -> Self {
        let position = if let Self::Text(s) = self {
            if names.contains(s) {
                return self.clone();
            }
            number::whole_text(s)
        } else {
            let x = self.num().trunc();
            (x.is_finite() && x.abs() < 9.0e18).then_some(x as i64)
        };
        position
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| names.get(i))
            .map_or_else(|| default.clone(), |s| Self::Text(s.clone()))
    }
}
