//! The type an output is stored as: a number rounded, clamped and made a
//! whole number, a float or a flag, as a typed variable keeps it.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;

use super::config::{OutType, Output, Round};
use crate::Fallible;
use crate::read;

#[derive(Clone, Copy)]
pub struct Cast {
    kind: OutType,
    round: Round,
    clamp: Option<[f64; 2]>,
}

impl Cast {
    /// The cast of an output, if it declares one; `round` and `clamp`
    /// need `type`.
    pub fn of(o: &Output) -> Fallible<Option<Self>> {
        let Some(kind) = o.kind else {
            if o.round.is_some() || o.clamp.is_some() {
                return Err("`round` and `clamp` need `type`".into());
            }
            return Ok(None);
        };
        if o.clamp
            .is_some_and(|[lo, hi]| lo.is_nan() || hi.is_nan() || lo > hi)
        {
            return Err("`clamp` must be [min, max] with min <= max".into());
        }
        let round = o.round.unwrap_or(match kind {
            OutType::Int => Round::Truncate,
            OutType::Float | OutType::Bool => Round::None,
        });
        Ok(Some(Self {
            kind,
            round,
            clamp: o.clamp,
        }))
    }

    /// The value in this type; null stays null, a value that is no number
    /// is NaN (an `int` NaN is null, a `bool` NaN false).
    pub fn apply(self, v: Dynamic) -> Dynamic {
        if v.is_unit() {
            return v;
        }
        let x = read::number_or_nan(Some(&v));
        let x = match self.round {
            Round::Truncate => x.trunc(),
            Round::Nearest => x.round(),
            Round::Floor => x.floor(),
            Round::None => x,
        };
        let x = match self.clamp {
            Some([lo, hi]) if !x.is_nan() => x.clamp(lo, hi),
            _ => x,
        };
        match self.kind {
            OutType::Float => Dynamic::from_float(x),
            OutType::Bool => Dynamic::from_bool(!x.is_nan() && x != 0.0),
            // Saturating, as `as` casts a float.
            #[allow(clippy::cast_possible_truncation)]
            OutType::Int if !x.is_nan() => Dynamic::from_int(x.trunc() as i64),
            OutType::Int => Dynamic::UNIT,
        }
    }
}
