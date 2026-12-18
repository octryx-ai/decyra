//! What a check normalizes before it compares: its value, and the keys of
//! the list in an index table of their own (`crate::index`).

use std::borrow::Cow;

use serde::Deserialize;

/// One normalization step of a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Normalize {
    /// Without leading and trailing whitespace (Unicode).
    Trim,
    /// In lower case (Unicode), e.g. for e-mail addresses.
    Lower,
}

/// The steps of a check as a set; their order does not matter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fold {
    trim: bool,
    lower: bool,
}

impl Fold {
    /// Compares as delivered.
    pub const NONE: Self = Self {
        trim: false,
        lower: false,
    };

    pub fn new(steps: &[Normalize]) -> Self {
        Self {
            trim: steps.contains(&Normalize::Trim),
            lower: steps.contains(&Normalize::Lower),
        }
    }

    /// `text` normalized; borrowed when no step can change it.
    pub fn apply(self, text: &str) -> Cow<'_, str> {
        let text = if self.trim { text.trim() } else { text };
        if self.lower {
            Cow::Owned(text.to_lowercase())
        } else {
            Cow::Borrowed(text)
        }
    }

    /// The index slot of its key table; `None` compares as delivered.
    pub(crate) fn slot(self) -> Option<usize> {
        match (self.trim, self.lower) {
            (false, false) => None,
            (true, false) => Some(0),
            (false, true) => Some(1),
            (true, true) => Some(2),
        }
    }
}
