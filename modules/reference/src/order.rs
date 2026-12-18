//! Which of two equally specific entries an index keeps (`duplicates`):
//! the first or last row, or the smallest or largest value. Values compare
//! like Python sorts them where they are comparable: numbers by value,
//! text by code point, arrays element by element; across kinds `null`,
//! booleans, numbers, text, arrays, then objects (by their JSON text).

use std::cmp::Ordering;

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Duplicates {
    /// The first row (default).
    #[default]
    First,
    /// The last row.
    Last,
    /// The smallest value; among equal values the first row.
    Min,
    /// The largest value; among equal values the first row.
    Max,
}

impl Duplicates {
    /// A key that is larger for the entry that wins; `ranks` orders the
    /// interned values.
    pub(crate) fn key(self, ranks: &[i64], value: u32, row: usize) -> (i64, i64) {
        let row = i64::try_from(row).unwrap_or(i64::MAX);
        let rank = usize::try_from(value)
            .ok()
            .and_then(|v| ranks.get(v))
            .copied()
            .unwrap_or_default();
        match self {
            Self::First => (0, -row),
            Self::Last => (0, row),
            Self::Min => (-rank, -row),
            Self::Max => (rank, -row),
        }
    }

    /// The order of `values` when the choice needs it (else empty).
    pub(crate) fn ranks(self, values: &[Value]) -> Vec<i64> {
        if matches!(self, Self::First | Self::Last) {
            return Vec::new();
        }
        let mut sorted: Vec<usize> = (0..values.len()).collect();
        sorted.sort_by(|a, b| compare(&values[*a], &values[*b]));
        let mut ranks = vec![0; values.len()];
        for (rank, value) in sorted.into_iter().enumerate() {
            ranks[value] = i64::try_from(rank).unwrap_or(i64::MAX);
        }
        ranks
    }
}

fn kind(value: &Value) -> u8 {
    match value {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Number(_) => 2,
        Value::String(_) => 3,
        Value::Array(_) => 4,
        Value::Object(_) => 5,
    }
}

/// A total order over JSON values (see the module).
pub(crate) fn compare(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (
                x.as_f64().unwrap_or(f64::NAN),
                y.as_f64().unwrap_or(f64::NAN),
            );
            x.total_cmp(&y)
        }
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Array(x), Value::Array(y)) => (x.iter().zip(y))
            .map(|(x, y)| compare(x, y))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| x.len().cmp(&y.len())),
        (Value::Object(_), Value::Object(_)) => a.to_string().cmp(&b.to_string()),
        _ => kind(a).cmp(&kind(b)),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Duplicates, compare};

    #[test]
    fn values_compare_like_python_sorts_them() {
        let mut values = vec![
            json!("b"),
            json!(10),
            json!([1, "b"]),
            json!(2.5),
            json!("a"),
            json!([1, "a"]),
            json!(null),
        ];
        values.sort_by(compare);
        let expected = json!([null, 2.5, 10, "a", "b", [1, "a"], [1, "b"]]);
        assert_eq!(serde_json::Value::Array(values), expected);
    }

    #[test]
    fn the_winner_has_the_largest_key() {
        let values = [json!("z"), json!("a")];
        let ranks = Duplicates::Min.ranks(&values);
        let min = |v, row| Duplicates::Min.key(&ranks, v, row);
        assert!(min(1, 5) > min(0, 0), "the smaller value wins");
        assert!(min(1, 0) > min(1, 5), "then the first row");
        let max = Duplicates::Max.ranks(&values);
        assert!(Duplicates::Max.key(&max, 0, 5) > Duplicates::Max.key(&max, 1, 0));
        assert!(Duplicates::Last.key(&[], 0, 2) > Duplicates::Last.key(&[], 0, 1));
        assert!(Duplicates::First.key(&[], 0, 1) > Duplicates::First.key(&[], 0, 2));
    }
}
