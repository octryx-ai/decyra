//! How a formula set computes numbers and compares values. Strict is the
//! default; the other modes serve scoring formulas (NaN instead of errors)
//! and converted rule languages (values read as other types).

use schemars::JsonSchema;
use serde::Deserialize;

/// `numbers`: what arithmetic does with blank and with results that are no
/// finite number.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Numbers {
    /// Blank in arithmetic and a result that is no finite number are errors.
    #[default]
    Strict,
    /// Blank in arithmetic is NaN; NaN and ±inf are results like others.
    Nan,
}

/// `compare`: how values of different types compare.
#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Compare {
    /// Numbers with numbers, text with text; other pairs are errors.
    #[default]
    Strict,
    /// `loose_eq` / `loose_lt`: text against a number compares as text,
    /// booleans are 1 and 0; arithmetic reads values with `to_num` and
    /// conditions with `to_truth`.
    Loose,
}

/// `divideByZero`: the value of `x / 0`.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Divide {
    Error,
    Nan,
    Zero,
}

/// The modes of one formula set, as the translator and the run-time
/// helpers see them.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Mode {
    pub numbers: Numbers,
    pub compare: Compare,
    pub divide: Divide,
}

impl Default for Mode {
    fn default() -> Self {
        Self::new(Numbers::Strict, Compare::Strict, None)
    }
}

pub const NAN: i64 = 1;
pub const LOOSE: i64 = 2;
pub const DIVIDE_NAN: i64 = 4;
pub const DIVIDE_ZERO: i64 = 8;

impl Mode {
    /// `divideByZero` defaults to `nan` with `numbers: nan`, else `error`.
    pub fn new(numbers: Numbers, compare: Compare, divide: Option<Divide>) -> Self {
        let divide = divide.unwrap_or(match numbers {
            Numbers::Strict => Divide::Error,
            Numbers::Nan => Divide::Nan,
        });
        Self {
            numbers,
            compare,
            divide,
        }
    }

    pub fn loose(self) -> bool {
        self.compare == Compare::Loose
    }

    /// The flags the run-time helpers take; 0 is strict.
    pub fn flags(self) -> i64 {
        let mut flags = 0;
        if self.numbers == Numbers::Nan {
            flags |= NAN;
        }
        if self.loose() {
            flags |= LOOSE;
        }
        flags
            | match self.divide {
                Divide::Error => 0,
                Divide::Nan => DIVIDE_NAN,
                Divide::Zero => DIVIDE_ZERO,
            }
    }
}
