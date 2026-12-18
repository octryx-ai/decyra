//! Field type `digits`: a value of digits only, configured per field
//! (`options`): characters to strip, the length, a check digit, whether it
//! is sensitive and how records show it. Without options it is the guess
//! for an unknown field of 13 to 19 digits with a valid mod-10 check digit,
//! sensitive and shown as `***`. A sensitive value is never part of a
//! message; without a `mask` it is fully redacted.

use std::sync::Arc;

use decyra_sdk::FieldType;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Checksum {
    #[default]
    None,
    Mod10,
}

/// How records show a sensitive value: the first `keepStart` and last
/// `keepEnd` digits, the rest as `*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Mask {
    keep_start: usize,
    keep_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    /// Characters removed before the check (e.g. `" -"`).
    #[serde(default)]
    strip: String,
    /// The number of digits, `[min, max]`.
    length: [usize; 2],
    #[serde(default)]
    checksum: Checksum,
    /// Hidden in records (default `true`).
    #[serde(default = "yes")]
    sensitive: bool,
    /// How records show a sensitive value; without one it is `***`.
    #[serde(default)]
    mask: Option<Mask>,
}

fn yes() -> bool {
    true
}

pub(crate) struct Digits {
    options: Options,
    guess: bool,
}

impl Digits {
    /// The type without options: the guess for unknown fields.
    pub(crate) fn guess() -> Self {
        Self {
            options: Options {
                strip: " -".into(),
                length: [13, 19],
                checksum: Checksum::Mod10,
                sensitive: true,
                mask: None,
            },
            guess: true,
        }
    }
}

impl FieldType for Digits {
    fn kind(&self) -> &'static str {
        "digits"
    }
    fn specificity(&self) -> u8 {
        if self.guess { 90 } else { 0 }
    }
    fn sensitive(&self) -> bool {
        self.options.sensitive
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let text = match value {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) if n.is_u64() => n.to_string(),
            _ => return Err("not digits".into()),
        };
        let o = &self.options;
        let digits: String = text.chars().filter(|c| !o.strip.contains(*c)).collect();
        let [min, max] = o.length;
        let fits =
            (min..=max).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        let checked = || {
            let values: Vec<u8> = digits.bytes().map(|b| b - b'0').collect();
            o.checksum == Checksum::None || decyra_sdk::checksum::mod10(&values)
        };
        if fits && checked() {
            Ok(json!(digits))
        } else if fits {
            Err("check digit not valid".into())
        } else {
            Err(format!("not {min} to {max} digits"))
        }
    }
    fn mask(&self, value: &Value) -> Value {
        let digits = value.as_str().unwrap_or_default();
        match self.options.mask {
            Some(Mask {
                keep_start,
                keep_end,
            }) if keep_start + keep_end < digits.len() => {
                let hidden = "*".repeat(digits.len() - keep_start - keep_end);
                let end = &digits[digits.len() - keep_end..];
                json!(format!("{}{hidden}{end}", &digits[..keep_start]))
            }
            _ => json!("***"),
        }
    }
    fn configured(&self, options: &Value) -> Result<Arc<dyn FieldType>, String> {
        let options: Options =
            serde_json::from_value(options.clone()).map_err(|e| format!("options: {e}"))?;
        let [min, max] = options.length;
        if min == 0 || min > max {
            return Err(format!(
                "options: length [{min}, {max}] is no range of digits"
            ));
        }
        if options.mask.is_some() && !options.sensitive {
            return Err("options: a mask belongs to a sensitive value".into());
        }
        Ok(Arc::new(Self {
            options,
            guess: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use decyra_sdk::FieldType;
    use serde_json::{Value, json};

    use super::Digits;

    fn configured(options: &Value) -> std::sync::Arc<dyn FieldType> {
        Digits::guess().configured(options).unwrap()
    }

    #[test]
    fn a_configured_digits_field_checks_strips_and_masks() {
        let field = configured(
            &json!({"strip": " -", "length": [6, 8], "checksum": "none", "mask": {"keepStart": 2, "keepEnd": 2}}),
        );
        assert_eq!(field.check(&json!("12-34 56")), Ok(json!("123456")));
        assert_eq!(field.check(&json!(1_234_567)), Ok(json!("1234567")));
        for bad in [
            json!("12345"),
            json!("123456789"),
            json!("12a456"),
            json!(true),
        ] {
            let error = field.check(&bad).unwrap_err();
            assert!(
                !error.contains("12"),
                "the value is never in a message: {error}"
            );
        }
        assert_eq!(field.mask(&json!("1234567")), json!("12***67"));
        assert_eq!(
            field.mask(&json!("1234")),
            json!("***"),
            "nothing left hidden: redacted"
        );
        assert!(field.sensitive());
    }

    #[test]
    fn without_a_mask_or_as_the_guess_a_value_is_redacted() {
        let field = configured(&json!({"length": [13, 19], "checksum": "mod10"}));
        assert_eq!(
            field.check(&json!("4111111111111111")),
            Ok(json!("4111111111111111"))
        );
        assert_eq!(
            field.check(&json!("4111111111111112")),
            Err("check digit not valid".into())
        );
        assert_eq!(field.mask(&json!("4111111111111111")), json!("***"));
        let guess = Digits::guess();
        assert_eq!((guess.specificity(), guess.sensitive()), (90, true));
        assert_eq!(guess.mask(&json!("4111111111111111")), json!("***"));
        let open = configured(&json!({"length": [1, 4], "sensitive": false}));
        assert!(!open.sensitive());
    }

    #[test]
    fn options_that_do_not_hold_together_are_refused() {
        for (options, says) in [
            (json!({"length": [5, 3]}), "no range"),
            (json!({"length": [0, 3]}), "no range"),
            (
                json!({"length": [1, 3], "sensitive": false, "mask": {"keepStart": 1, "keepEnd": 1}}),
                "belongs to a sensitive",
            ),
            (json!({"length": [1, 3], "color": "red"}), "unknown field"),
            (json!({"strip": " "}), "missing field"),
        ] {
            let refused = Digits::guess().configured(&options).err().unwrap();
            assert!(refused.contains(says), "{options}: {refused}");
        }
    }
}
