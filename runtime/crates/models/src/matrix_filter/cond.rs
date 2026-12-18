//! One condition on a row: a column (or its difference to a field of
//! `from`) compared with a literal, a list or a field, as numbers or as
//! text (case, wildcards, category positions).

#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use std::borrow::Cow;

use crate::Dynamic;

use super::config::{Compare, Condition, Op, Pre};
use super::grid::Grid;
use crate::Fallible;
use crate::classify::{Pattern, Wildcards, lowercase, lowercase_into};
use crate::forms::{self, NonNumber, NumberText};

/// Where a name of the model is read.
pub trait Slots {
    fn column(&mut self, name: &str) -> usize;
    /// A field of `from`, or (`@name`) an output of an earlier filter.
    fn field(&mut self, name: &str) -> Fallible<usize>;
}

/// How the model reads values as text and as numbers.
#[derive(Clone, Copy, Default)]
pub struct Forms {
    pub number_text: NumberText,
    pub non_number: NonNumber,
}

impl Forms {
    fn number(self, v: Option<&Dynamic>) -> f64 {
        forms::number_as(v, self.non_number)
    }

    fn text(self, v: Option<&Dynamic>, buf: &mut String) {
        forms::text_as(v, self.number_text, buf);
    }
}

pub struct Cond {
    column: usize,
    pre: Pre,
    of: Option<usize>,
    op: Op,
    right: Right,
    number: bool,
    ignore_case: bool,
    wildcards: Wildcards,
    categories: Option<Vec<String>>,
    forms: Forms,
}

enum Right {
    Sides(Vec<Side>),
    Field(usize),
}

/// One right-hand value prepared for every kind of comparison.
#[derive(Clone)]
pub struct Side {
    text: String,
    number: f64,
    pattern: Option<Pattern>,
    /// A whole number that is no category name: compare positions.
    position: bool,
}

/// The texts of one comparison, kept between rows.
#[derive(Default)]
pub struct Scratch {
    text: String,
    lower: String,
}

impl Cond {
    pub fn new(c: &Condition, slots: &mut impl Slots, forms: Forms) -> Fallible<Self> {
        let needs_of = !matches!(c.pre, Pre::Value | Pre::Len);
        if needs_of != c.of.is_some() {
            return Err(format!(
                "column '{}': `of` goes with `absDiff` / `posDiff`",
                c.column
            ));
        }
        let mut cond = Self {
            column: slots.column(&c.column),
            pre: c.pre,
            of: c.of.as_deref().map(|f| slots.field(f)).transpose()?,
            op: c.op,
            right: Right::Sides(Vec::new()),
            number: c.compare == Compare::Number || needs_of || c.pre == Pre::Len,
            ignore_case: c.ignore_case,
            wildcards: c.wildcards,
            categories: c.categories.clone(),
            forms,
        };
        cond.right = match (&c.value, &c.values, &c.field) {
            (Some(v), None, None) => Right::Sides(vec![cond.side(Some(&scalar(v)?))]),
            (None, Some(vs), None) if matches!(c.op, Op::In | Op::NotIn) => Right::Sides(
                vs.iter()
                    .map(|v| Ok(cond.side(Some(&scalar(v)?))))
                    .collect::<Fallible<_>>()?,
            ),
            (None, None, Some(f)) => Right::Field(slots.field(f)?),
            _ => {
                return Err(format!(
                    "column '{}': one of `value`, `values` (with `in` / `notIn`) or `field`",
                    c.column
                ));
            }
        };
        Ok(cond)
    }

    fn side(&self, v: Option<&Dynamic>) -> Side {
        let mut text = String::new();
        self.forms.text(v, &mut text);
        if self.ignore_case {
            text = lowercase(&text);
        }
        let wild = self.wildcards.in_text(&text);
        let named = self.categories.as_ref().is_some_and(|c| c.contains(&text));
        let whole = text.strip_prefix('-').unwrap_or(&text);
        Side {
            number: self.forms.number(v),
            pattern: wild.then(|| Pattern::new(&text, self.wildcards == Wildcards::Glob)),
            position: self.categories.is_some()
                && !named
                && !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit()),
            text,
        }
    }

    /// The right side for this evaluation (a field's list gives one side
    /// per item).
    pub fn sides<'a>(&'a self, vars: &[Option<Dynamic>]) -> Cow<'a, [Side]> {
        match &self.right {
            Right::Sides(sides) => Cow::Borrowed(sides),
            Right::Field(f) => {
                let value = vars[*f].as_ref();
                #[cfg(not(feature = "legacy-rhai"))]
                let items = value.and_then(|v| {
                    if let Dynamic::List(a) = v {
                        Some(a.clone())
                    } else {
                        None
                    }
                });
                #[cfg(feature = "legacy-rhai")]
                let items = value.and_then(|v| v.read_lock::<rhai::Array>().map(|a| a.clone()));
                Cow::Owned(match items {
                    Some(items) if matches!(self.op, Op::In | Op::NotIn) => {
                        items.iter().map(|i| self.side(Some(i))).collect()
                    }
                    _ => vec![self.side(value)],
                })
            }
        }
    }

    /// The number the condition compares: the cell's, a difference with a
    /// field, or the length of the cell's text; NaN for a text comparison.
    fn number_of(&self, cell: Option<&Dynamic>, vars: &[Option<Dynamic>], s: &mut Scratch) -> f64 {
        let f = self.forms;
        match (self.pre, self.of) {
            _ if !self.number => f64::NAN,
            (Pre::AbsDiff, Some(of)) => (f.number(cell) - f.number(vars[of].as_ref())).abs(),
            (Pre::PosDiff, Some(of)) => (f.number(vars[of].as_ref()) - f.number(cell)).max(0.0),
            (Pre::Len, _) => {
                f.text(cell, &mut s.text);
                #[allow(clippy::cast_precision_loss)]
                let n = s.text.chars().count() as f64;
                n
            }
            _ => f.number(cell),
        }
    }

    pub fn holds(
        &self,
        grid: &Grid,
        row: usize,
        vars: &[Option<Dynamic>],
        sides: &[Side],
        s: &mut Scratch,
    ) -> bool {
        let cell = grid.cell(row, self.column);
        let f = self.forms;
        let number = self.number_of(cell, vars, s);
        let texts = matches!(
            self.op,
            Op::Contains | Op::NotContains | Op::BeginsWith | Op::EndsWith
        );
        if self.number && !texts {
            s.text.clear();
        } else if self.pre == Pre::Value {
            f.text(cell, &mut s.text);
        } else {
            f.text(Some(&Dynamic::from_float(number)), &mut s.text);
        }
        if self.ignore_case && !s.text.is_empty() {
            s.lower.clear();
            lowercase_into(&s.text, &mut s.lower);
            std::mem::swap(&mut s.text, &mut s.lower);
        }
        let any = |s: &Scratch| sides.iter().any(|side| self.equal(number, &s.text, side));
        match self.op {
            Op::In => any(s),
            Op::NotIn => !any(s),
            Op::Ne => !sides
                .first()
                .is_some_and(|side| self.equal(number, &s.text, side)),
            op => sides
                .first()
                .is_some_and(|side| self.compare(op, number, &s.text, side)),
        }
    }

    fn equal(&self, number: f64, text: &str, side: &Side) -> bool {
        self.compare(Op::Eq, number, text, side)
    }

    // Numbers compare exactly (no tolerance).
    #[allow(clippy::float_cmp)]
    fn compare(&self, op: Op, a: f64, text: &str, side: &Side) -> bool {
        let ordered = matches!(op, Op::Eq | Op::Lt | Op::Le | Op::Gt | Op::Ge);
        if self.number && ordered {
            let b = side.number;
            return match op {
                Op::Eq => a == b,
                Op::Lt => a < b,
                Op::Le => a <= b,
                Op::Gt => a > b,
                _ => a >= b,
            };
        }
        let position = side.position.then(|| self.position(text)).flatten();
        let a = position.as_deref().unwrap_or(text);
        let b = side.text.as_str();
        match op {
            Op::Eq => side.pattern.as_ref().map_or(a == b, |p| p.matches(a)),
            Op::Lt => a < b,
            Op::Le => a <= b,
            Op::Gt => a > b,
            Op::Ge => a >= b,
            Op::Contains => a.contains(b),
            Op::NotContains => !a.contains(b),
            Op::BeginsWith => a.starts_with(b),
            Op::EndsWith => a.ends_with(b),
            Op::Ne | Op::In | Op::NotIn => unreachable!("handled by `holds`"),
        }
    }

    /// The position of a category name, as text.
    fn position(&self, name: &str) -> Option<String> {
        let categories = self.categories.as_ref()?;
        categories
            .iter()
            .position(|c| c == name)
            .map(|i| i.to_string())
    }
}

/// A literal of the model as a value: text, number, boolean or null.
pub fn scalar(v: &serde_json::Value) -> Fallible<Dynamic> {
    use serde_json::Value;
    Ok(match v {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from_bool(*b),
        Value::Number(n) => Dynamic::from_float(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.as_str().into(),
        other => return Err(format!("{other}: expected a text, number, boolean or null")),
    })
}
