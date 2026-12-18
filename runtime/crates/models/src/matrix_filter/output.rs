//! The aggregates of the rows that passed a filter. Sums are exact and
//! rounded once (`sum.rs`); the value when no row passed and the stored
//! type are chosen per output.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;

use super::cast::Cast;
use super::cond::{Forms, Slots, scalar};
use super::config::{Aggregate, OnEmpty, Output, Variance};
use super::grid::View;
use super::sum::{fsum, stddev};
use crate::Fallible;
use crate::forms;

pub struct Out {
    op: Aggregate,
    column: Option<usize>,
    bounds: Option<[f64; 2]>,
    sample: bool,
    field: Option<usize>,
    separator: String,
    default: Dynamic,
    on_empty: Option<OnEmpty>,
    /// The field holding the value before the step (`onEmpty: keep`).
    previous: Option<usize>,
    cast: Option<Cast>,
    forms: Forms,
}

impl Out {
    pub fn new(o: &Output, slots: &mut impl Slots, forms: Forms) -> Fallible<Self> {
        let at = |e: &str| format!("output '{}': {e}", o.name);
        check(o).map_err(|e| at(&e))?;
        Ok(Self {
            op: o.op,
            column: o.column.as_deref().map(|c| slots.column(c)),
            bounds: o.bounds,
            sample: o.variance == Variance::Sample,
            field: o
                .field
                .as_deref()
                .map(|f| slots.field(f))
                .transpose()
                .map_err(|e| at(&e))?,
            separator: o.separator.clone(),
            default: o
                .default
                .as_ref()
                .map_or(Ok(Dynamic::UNIT), scalar)
                .map_err(|e| at(&e))?,
            on_empty: o.on_empty,
            previous: o
                .previous
                .as_deref()
                .map(|f| slots.field(f))
                .transpose()
                .map_err(|e| at(&e))?,
            cast: Cast::of(o).map_err(|e| at(&e))?,
            forms,
        })
    }

    /// The value over the rows `passed` (positions in the grid), in the
    /// output's type; `None` when it is kept (not written).
    pub fn value(&self, view: View, passed: &[usize], vars: &[Option<Dynamic>]) -> Option<Dynamic> {
        let value = match self.on_empty {
            Some(empty) if passed.is_empty() => match empty {
                OnEmpty::Keep => return self.previous.and_then(|f| vars[f].clone()),
                OnEmpty::False => Dynamic::FALSE,
                OnEmpty::Zero => Dynamic::from_float(0.0),
                OnEmpty::Default => self.default.clone(),
            },
            _ => self.aggregate(view, passed, vars),
        };
        Some(match self.cast {
            Some(cast) => cast.apply(value),
            None => value,
        })
    }

    fn aggregate(&self, view: View, passed: &[usize], vars: &[Option<Dynamic>]) -> Dynamic {
        use Aggregate::{Last, LastRow, RowNumbers, Rows, Text, Values};
        let (grid, column) = (view.grid(), self.column.unwrap_or_default());
        let cells = || passed.iter().map(move |&r| grid.cell(r, column));
        let non = self.forms.non_number;
        let numbers = || cells().map(move |c| forms::number_as(c, non));
        #[allow(clippy::cast_precision_loss)]
        let k = passed.len() as f64;
        let number = |x: f64| self.clamp(x);
        match self.op {
            Aggregate::Count => number(k),
            Aggregate::Signal => Dynamic::from_bool(!passed.is_empty()),
            Aggregate::Distinct => number(distinct(cells(), self.forms.number_text)),
            Aggregate::Sum | Aggregate::BoundedSum => number(fsum(numbers())),
            Text | Values | Rows | RowNumbers => self.listing(view, passed),
            _ if passed.is_empty() => self.default.clone(),
            Last | LastRow => self.listing(view, passed),
            Aggregate::Min => number(numbers().fold(f64::NAN, f64::min)),
            Aggregate::Max => number(numbers().fold(f64::NAN, f64::max)),
            Aggregate::Mean => number(fsum(numbers()) / k),
            Aggregate::Stddev => number(stddev(numbers(), self.sample)),
            Aggregate::Zscore => {
                let x = forms::number_as(self.field.and_then(|f| vars[f].as_ref()), non);
                let (mean, sd) = (fsum(numbers()) / k, stddev(numbers(), self.sample));
                number(if sd > 0.0 { (x - mean) / sd } else { 0.0 })
            }
        }
    }

    /// The aggregates that list or pick rows and cells.
    fn listing(&self, view: View, passed: &[usize]) -> Dynamic {
        let (grid, column) = (view.grid(), self.column.unwrap_or_default());
        let number = |r: usize| row_number(view.number(r));
        let cells = || passed.iter().map(move |&r| grid.cell(r, column));
        let list = |items: Vec<Dynamic>| Dynamic::from_array(items);
        match self.op {
            Aggregate::Text => Dynamic::from(self.join(cells())),
            Aggregate::Values => list(
                cells()
                    .map(|c| c.cloned().unwrap_or(Dynamic::UNIT))
                    .collect(),
            ),
            Aggregate::Rows => list(grid.rows(passed)),
            Aggregate::RowNumbers => list(passed.iter().map(|&r| number(r)).collect()),
            Aggregate::Last => cells()
                .next_back()
                .flatten()
                .cloned()
                .unwrap_or(Dynamic::UNIT),
            _ => passed.last().map_or(Dynamic::UNIT, |&r| number(r)),
        }
    }

    fn clamp(&self, x: f64) -> Dynamic {
        let x = self
            .bounds
            .map_or(x, |[lo, hi]| if x.is_nan() { x } else { x.clamp(lo, hi) });
        Dynamic::from_float(x)
    }

    fn join<'a>(&self, cells: impl Iterator<Item = Option<&'a Dynamic>>) -> String {
        let (mut out, mut text) = (String::new(), String::new());
        for (i, cell) in cells.enumerate() {
            if i > 0 {
                out.push_str(&self.separator);
            }
            forms::text_as(cell, self.forms.number_text, &mut text);
            out.push_str(&text);
        }
        out
    }
}

/// The 1-based number of a row.
fn row_number(r: usize) -> Dynamic {
    Dynamic::from_int(i64::try_from(r + 1).unwrap_or(i64::MAX))
}

#[allow(clippy::cast_precision_loss)]
fn distinct<'a>(cells: impl Iterator<Item = Option<&'a Dynamic>>, form: forms::NumberText) -> f64 {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut text = String::new();
    for cell in cells {
        forms::text_as(cell, form, &mut text);
        if !seen.contains(text.as_str()) {
            seen.insert(text.clone());
        }
    }
    seen.len() as f64
}

/// The rules between an output's fields.
fn check(o: &Output) -> Fallible<()> {
    use Aggregate::{BoundedSum, Count, LastRow, RowNumbers, Rows, Signal, Text, Values, Zscore};
    let rowwise = matches!(o.op, Count | Signal | Rows | LastRow | RowNumbers);
    if rowwise == o.column.is_some() {
        return Err(
            "`column` goes with every aggregate but count, signal, rows, lastRow, rowNumbers"
                .into(),
        );
    }
    if (o.op == Zscore) != o.field.is_some() {
        return Err("`field` goes with `zscore`".into());
    }
    if o.op == BoundedSum && o.bounds.is_none() {
        return Err("`boundedSum` needs `bounds`".into());
    }
    if o.bounds
        .is_some_and(|[lo, hi]| lo.is_nan() || hi.is_nan() || lo > hi)
    {
        return Err("`bounds` must be [lo, hi] with lo <= hi".into());
    }
    if o.previous.is_some() && o.on_empty != Some(OnEmpty::Keep) {
        return Err("`previous` goes with `onEmpty: keep`".into());
    }
    if o.kind.is_some() && matches!(o.op, Text | Values | Rows | RowNumbers) {
        return Err("`type` goes with aggregates that give one value".into());
    }
    Ok(())
}
