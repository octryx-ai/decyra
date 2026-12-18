//! Pipeline values as rule variables. A number goes to the engine as a
//! number where no active condition reads its variable as text (nothing is
//! formatted and parsed again); elsewhere every value is text, as the engine
//! has always read it (numbers it parses itself, exactly).

use std::collections::HashMap;

use canonical_rule_engine::{InputValue, Number, Usage};
use serde_json::Value;

/// The inputs object as `(variable, value)` pairs; `null` is absent. `usage`
/// by upper-case name, as `Engine::variables` reports it. Only the variables
/// an active condition reads go to the engine: the others never change a
/// decision, so they may be anything (a list, a long text), as when a step
/// passes its whole stream map.
pub(crate) fn entries(
    inputs: &Value,
    usage: &HashMap<String, Usage>,
) -> Result<Vec<(String, Option<InputValue>)>, String> {
    let Value::Object(map) = inputs else {
        return Err(format!("inputs must be an object, got {inputs}"));
    };
    map.iter()
        .filter_map(|(name, value)| {
            let read = usage.get(&name.to_uppercase())?;
            Some(input(name, value, read.text).map(|v| (name.clone(), v)))
        })
        .collect()
}

fn input(name: &str, value: &Value, as_text: bool) -> Result<Option<InputValue>, String> {
    if let (Value::Number(n), false) = (value, as_text) {
        let number = if let Some(i) = n.as_i64() {
            Some(Number::from_i64(i))
        } else if n.is_f64() {
            n.as_f64().and_then(|f| Number::from_f64(f).ok())
        } else {
            None // beyond i64: as text, as before
        };
        if let Some(number) = number {
            return Ok(Some(InputValue::Number(number)));
        }
    }
    Ok(text(name, value)?.map(InputValue::Text))
}

/// Integers in decimal, other numbers in the shortest form that reads back
/// the same (`0.1`, `1e-5`), booleans `true`/`false`.
fn text(name: &str, value: &Value) -> Result<Option<String>, String> {
    Ok(Some(match value {
        Value::Null => return Ok(None),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => format!("{f:?}"),
            _ => n.to_string(),
        },
        Value::Array(_) | Value::Object(_) => {
            return Err(format!(
                "input '{name}' must be text, a number or a boolean"
            ));
        }
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use canonical_rule_engine::{InputValue, Number, Usage};
    use serde_json::json;

    use super::entries;

    fn text(s: &str) -> InputValue {
        InputValue::Text(s.to_owned())
    }

    #[test]
    fn values_reach_the_rules_as_text_where_a_rule_reads_text() {
        let inputs = json!({"a": "CH", "b": 250, "c": 0.1, "d": 1e-5, "e": true, "f": null});
        let read = Usage {
            text: true,
            number: true,
        };
        let usage: HashMap<String, Usage> = ["A", "B", "C", "D", "E", "F"]
            .map(|n| (n.to_owned(), read))
            .into();
        assert_eq!(
            entries(&inputs, &usage).unwrap(),
            [
                ("a".into(), Some(text("CH"))),
                ("b".into(), Some(text("250"))),
                ("c".into(), Some(text("0.1"))),
                ("d".into(), Some(text("1e-5"))),
                ("e".into(), Some(text("true"))),
                ("f".into(), None),
            ]
        );
        // A variable no rule reads does not reach the engine, whatever it is.
        let unread = json!({"x": 1, "m": [[1, 2]], "long": "y".repeat(5000)});
        assert_eq!(entries(&unread, &usage).unwrap(), []);
    }

    #[test]
    fn numbers_read_only_as_numbers_go_as_numbers() {
        let number = Usage {
            text: false,
            number: true,
        };
        let usage: HashMap<String, Usage> =
            [("AMOUNT".to_owned(), number), ("SCORE".to_owned(), number)].into();
        let got = entries(&json!({"amount": 250, "score": 0.1}), &usage).unwrap();
        assert_eq!(
            got,
            [
                (
                    "amount".into(),
                    Some(InputValue::Number(Number::from_i64(250)))
                ),
                (
                    "score".into(),
                    Some(InputValue::Number(Number::from_f64(0.1).unwrap()))
                ),
            ]
        );
        // Beyond i64 a number stays text; text stays text.
        let big = entries(&json!({"amount": u64::MAX, "score": "7"}), &usage).unwrap();
        assert_eq!(
            big,
            [
                ("amount".into(), Some(text("18446744073709551615"))),
                ("score".into(), Some(text("7")))
            ]
        );
    }

    #[test]
    fn lists_and_objects_are_refused_where_read() {
        let read = Usage {
            text: true,
            number: false,
        };
        let usage: HashMap<String, Usage> = [("A".to_owned(), read)].into();
        assert!(entries(&json!({"a": [1]}), &usage).is_err());
        assert!(entries(&json!({"a": {"b": 1}}), &usage).is_err());
        assert!(entries(&json!([1]), &HashMap::new()).is_err());
    }
}
