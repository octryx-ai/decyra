//! The short forms of a fuzzy model: a term as its bare name, a list's data
//! column as its name or with a type, and the type of an output's value.

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::Term;

/// A term as written in a list: its name alone (`a`, the term of a
/// `degrees` or `list` output) or the whole term. The schema of `terms`;
/// `terms()` reads it.
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code, reason = "only the schema; `terms()` deserialises")]
pub enum TermForm {
    Name(String),
    Term(Box<Term>),
}

/// `terms` as written: a list, or a map from term name to its short form.
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code, reason = "only the schema; `terms()` deserialises")]
pub enum TermsForm {
    List(Vec<TermForm>),
    Map(std::collections::BTreeMap<String, ShortTerm>),
}

/// A term in the map form: nothing (the name only), `x > 250` (also `>=`,
/// `<`, `<=`, `=`; `x` may be left out when quoted), `not <term>`, a list
/// of names (`oneOf`), `{85: 0, 95: 1}` (points: value → degree, rising
/// values), or today's keys without `name`.
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code, reason = "only the schema; `terms()` deserialises")]
pub enum ShortTerm {
    Text(String),
    Names(Vec<String>),
    Keys(Map<String, Value>),
}

/// The terms of a variable: a list (a bare text is `{name: …}`) or a map
/// from name to short form, in the written order. A term that is no short
/// form keeps the full term's error.
pub fn terms<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Term>, D::Error> {
    match Value::deserialize(d)? {
        Value::Array(items) => (items.into_iter())
            .map(|item| match item {
                Value::String(name) => Ok(Term::named(name)),
                // YAML reads `[false, true]` and `[1, 2]` as values: their text is the name.
                Value::Bool(_) | Value::Number(_) => Ok(Term::named(item.to_string())),
                other => serde_json::from_value(other).map_err(serde::de::Error::custom),
            })
            .collect(),
        Value::Object(map) => (map.into_iter())
            .map(|(name, form)| {
                short(name.clone(), form).map_err(|e| format!("term '{name}': {e}"))
            })
            .collect::<Result<_, _>>()
            .map_err(serde::de::Error::custom),
        other => Err(serde::de::Error::custom(format!(
            "terms are a list or a map, not {other}"
        ))),
    }
}

/// One term of the map form.
fn short(name: String, form: Value) -> Result<Term, String> {
    match form {
        Value::Null => Ok(Term::named(name)),
        Value::String(text) => compared(name, &text),
        Value::Array(names) => Ok(Term {
            one_of: Some(names),
            ..Term::named(name)
        }),
        Value::Object(map)
            if !map.is_empty() && map.keys().all(|k| k.trim().parse::<f64>().is_ok()) =>
        {
            Ok(Term {
                points: Some(point_map(map)?),
                ..Term::named(name)
            })
        }
        Value::Object(mut map) => {
            map.insert("name".into(), Value::String(name));
            serde_json::from_value(Value::Object(map)).map_err(|e| e.to_string())
        }
        other => Err(format!("no term form: {other}")),
    }
}

/// `x > 250` (or `> 250`), `>=`, `<`, `<=`, `=`; `not <term>`.
fn compared(name: String, text: &str) -> Result<Term, String> {
    let text = text.trim();
    if let Some(other) = text.strip_prefix("not ") {
        return Ok(Term {
            not: Some(other.trim().to_owned()),
            ..Term::named(name)
        });
    }
    let rest = text.strip_prefix('x').map_or(text, str::trim_start);
    let (op, number) = [">=", "<=", ">", "<", "="]
        .iter()
        .find_map(|op| rest.strip_prefix(op).map(|n| (*op, n.trim())))
        .ok_or_else(|| {
            format!(
                "'{text}' is no comparison (x > n, x >= n, x < n, x <= n, x = n) or `not <term>`"
            )
        })?;
    let n: f64 = number
        .parse()
        .map_err(|_| format!("'{text}': '{number}' is no number"))?;
    let mut term = Term::named(name);
    match op {
        ">=" => term.ge = Some(n),
        "<=" => term.le = Some(n),
        ">" => term.gt = Some(n),
        "<" => term.lt = Some(n),
        _ => term.eq = Some(n),
    }
    Ok(term)
}

/// The inputs or outputs of a model: a list, or a map from name to the
/// variable without its `name`, in the written order.
pub fn named<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let items = match Value::deserialize(d)? {
        Value::Array(items) => items,
        Value::Object(map) => (map.into_iter())
            .map(|(name, var)| match var {
                Value::Object(mut fields) => {
                    fields.insert("name".into(), Value::String(name));
                    Ok(Value::Object(fields))
                }
                other => Err(format!("'{name}' is a map of its settings, not {other}")),
            })
            .collect::<Result<_, _>>()
            .map_err(serde::de::Error::custom)?,
        other => {
            return Err(serde::de::Error::custom(format!(
                "a list or a map, not {other}"
            )));
        }
    };
    (items.into_iter())
        .map(|item| serde_json::from_value(item).map_err(serde::de::Error::custom))
        .collect()
}

/// `inputs` or `outputs` as written: a list, or a map from name to the
/// variable's settings.
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code, reason = "only the schema; `named()` deserialises")]
pub enum NamedForm<T> {
    List(Vec<T>),
    Map(std::collections::BTreeMap<String, Map<String, Value>>),
}

/// The type an output's value is stored as.
#[derive(Deserialize, schemars::JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum NumberType {
    /// A whole number: after `rounding`, truncated when there is none.
    Int,
    Float,
}

/// A data column of a `list` output: its name, or its name with a type as
/// a table layout writes a column (`{name, type, categories, min, max}`).
#[derive(schemars::JsonSchema, Clone, Debug)]
#[schemars(untagged)]
pub enum ListColumn {
    Name(String),
    Typed(serde_json::Map<String, Value>),
}

impl ListColumn {
    pub fn name(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Typed(map) => map.get("name").and_then(Value::as_str).unwrap_or_default(),
        }
    }

    /// The column's type without its name; none for a bare name.
    pub fn ty(&self) -> Option<Value> {
        let Self::Typed(map) = self else {
            return None;
        };
        let mut ty = map.clone();
        ty.remove("name");
        Some(Value::Object(ty))
    }
}

impl<'de> Deserialize<'de> for ListColumn {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(name) => Ok(Self::Name(name)),
            Value::Object(map)
                if map.get("name").is_some_and(Value::is_string) && map.contains_key("type") =>
            {
                Ok(Self::Typed(map))
            }
            other => Err(serde::de::Error::custom(format!(
                "a data column is a name or {{name, type, …}}, not {other}"
            ))),
        }
    }
}

/// `points` as a list of `[x, degree]` pairs or a map `x → degree`.
#[derive(schemars::JsonSchema)]
#[schemars(untagged)]
#[allow(dead_code, reason = "only the schema; `points()` deserialises")]
pub enum PointsForm {
    Pairs(Vec<[f64; 2]>),
    Map(std::collections::BTreeMap<String, f64>),
}

/// The points of a term: pairs, or a map from value to degree in the
/// written order.
pub fn points<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<[f64; 2]>>, D::Error> {
    match Value::deserialize(d)? {
        Value::Null => Ok(None),
        Value::Object(map) => point_map(map).map(Some).map_err(serde::de::Error::custom),
        pairs => serde_json::from_value(pairs)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn point_map(map: Map<String, Value>) -> Result<Vec<[f64; 2]>, String> {
    (map.into_iter())
        .map(|(x, y)| {
            let at: f64 = x
                .trim()
                .parse()
                .map_err(|_| format!("'{x}' is no value of a point"))?;
            let degree = y
                .as_f64()
                .ok_or_else(|| format!("the degree at {x} is no number"))?;
            Ok([at, degree])
        })
        .collect()
}
