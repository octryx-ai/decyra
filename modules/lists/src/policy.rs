//! What keys must look like and which keys are sensitive, by configuration:
//! a `digits` format for a key type (`formats`, by its exact name; a name
//! never implies a format) and the sensitive-key policy (`sensitive`), on by
//! default. The policy finds keys that must not be in a list (an error in
//! `decyra lists check`) and masks them wherever a key is shown; a
//! configuration may widen it, never narrow it.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::contract::Format;

/// A key of digits only: `min` to `max` of them; fewer than `broadBelow`
/// is allowed but warned about as too broad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Digits {
    pub min: u8,
    pub max: u8,
    #[serde(default)]
    pub broad_below: Option<u8>,
}

/// Sensitive keys: `minDigits` to `maxDigits` digits (spaces and dashes
/// aside) and, with `checksum`, a valid mod-10 check digit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SensitiveKeys {
    pub min_digits: u8,
    pub max_digits: u8,
    pub checksum: bool,
}

/// The default sensitive-key policy: 13 to 19 digits with a valid mod-10
/// check digit.
pub const SENSITIVE_DEFAULT: SensitiveKeys = SensitiveKeys {
    min_digits: 13,
    max_digits: 19,
    checksum: true,
};

impl Default for SensitiveKeys {
    fn default() -> Self {
        SENSITIVE_DEFAULT
    }
}

impl SensitiveKeys {
    /// Whether `key` falls under the policy.
    pub fn matches(&self, key: &str) -> bool {
        let digits: Option<Vec<u8>> = key
            .chars()
            .filter(|c| !matches!(c, ' ' | '-'))
            .map(|c| c.to_digit(10).and_then(|d| u8::try_from(d).ok()))
            .collect();
        let Some(digits) = digits else {
            return false;
        };
        let n = digits.len();
        (usize::from(self.min_digits)..=usize::from(self.max_digits)).contains(&n)
            && (!self.checksum || mod10(&digits))
    }

    /// The policy only when it covers at least what the default covers.
    pub fn checked(self) -> Result<Self, String> {
        let wider = self.min_digits <= SENSITIVE_DEFAULT.min_digits
            && self.max_digits >= SENSITIVE_DEFAULT.max_digits;
        if wider && self.min_digits <= self.max_digits {
            Ok(self)
        } else {
            Err(format!(
                "sensitive: {}–{} digits cover less than the default {}–{}; a policy may only widen it",
                self.min_digits,
                self.max_digits,
                SENSITIVE_DEFAULT.min_digits,
                SENSITIVE_DEFAULT.max_digits
            ))
        }
    }

    /// `key` as tools and reports show it: a sensitive key of 13 or more
    /// digits with only its first six and last four, a shorter one (a widened
    /// policy) with at most its last four and never more than half; every
    /// other key as it is.
    pub fn shown(&self, key: &str) -> String {
        if !self.matches(key) {
            return key.to_owned();
        }
        let digits: Vec<char> = key.chars().filter(char::is_ascii_digit).collect();
        let n = digits.len();
        let (head, last) = if n >= 13 { (6, 4) } else { (0, 4.min(n / 2)) };
        let tail = n - last;
        let hidden = "*".repeat(tail - head);
        format!(
            "{}{hidden}{}",
            String::from_iter(&digits[..head]),
            String::from_iter(&digits[tail..])
        )
    }
}

pub use decyra_sdk::checksum::mod10;

/// The key rules of a list source (`keys:` of a `lists` datasource,
/// `listKeys:` of an `appcenter` one, the file of `decyra lists check
/// --keys`): formats by exact key type and the sensitive-key policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyPolicy {
    /// Key type → its format (`cidr`, `range`, `entity` or `{digits: {min, max, broadBelow}}`).
    #[serde(default)]
    pub formats: BTreeMap<String, Format>,
    /// The sensitive-key policy; the default when left out.
    #[serde(default)]
    pub sensitive: SensitiveKeys,
}

impl KeyPolicy {
    /// The policy when its sensitive part widens the default.
    pub fn checked(self) -> Result<Self, String> {
        Ok(Self {
            sensitive: self.sensitive.checked()?,
            ..self
        })
    }
}
