//! The query form of a matrix filter model, lowered into today's form
//! before the model is read (`Plan::parse`), so both forms of a filter are
//! the same model. `decyra model-form` prints the lowered form.
//!
//! ```yaml
//! types: {CH_count: {type: int, min: 0, max: 255}}   # outputs and $fields
//! M_Card_Hist:                                        # the filters of one list, in order
//!   - where: FraudMark = 1
//!     outputs: {CH_fraud_count: COUNT()}
//!   - where: Timestamp < $Timestamp
//!     scan: last
//!     count: 50
//!     outputs:
//!       CH_amount_zScore: {is: ZSCORE(AmountX100, $AmountX100), onEmpty: default}
//! ```
//!
//! A filter without `where` lets every row pass. An output is
//! `name: FUNCTION(…)` or `name: {is: FUNCTION(…), <settings of today's
//! output>}`; its declared type gives `round` and `clamp` (int: its `round`,
//! else `truncate`, and `[min, max]`), `type: float` or `type: bool`, and
//! with `onEmpty: default` the `default` (the type's, else 0); a setting
//! written on the output wins. A key of the model that names a list is a
//! group (`rows` of its filters); `filters:` may also hold query filters.

use serde_json::{Map, Value, json};

use super::lex::{Token, tokens};
use super::where_::when;

mod declared;
mod lists;
mod unresolved;

use declared::{declared, from_type, kind};

/// The types a query-form model declares, one entry per name (none for a
/// model in today's form).
pub fn declared_types(model: &Value) -> Map<String, Value> {
    declared(model.get("types")).unwrap_or_default()
}
use unresolved::unresolved;

/// Keys of today's model; any other key holding a list is a group.
const MODEL: [&str; 6] = [
    "columns",
    "lists",
    "numberText",
    "nonNumber",
    "filters",
    "defaults",
];

/// `model` in today's form; a model in today's form as it is.
pub fn lower(model: &Value) -> Result<Value, String> {
    let Some(object) = model.as_object() else {
        return Ok(model.clone());
    };
    if let Some(why) = unresolved(model) {
        return Err(why.into());
    }
    let types = declared(object.get("types"))?;
    let defaults = output_defaults(object);
    let numeric = |name: &str| {
        types
            .get(name)
            .is_some_and(|t| matches!(kind(t), "int" | "float"))
    };
    let mut out = Map::new();
    let mut filters = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for (key, value) in object {
        match (key.as_str(), value) {
            ("types", _) => {}
            ("filters", Value::Array(list)) => {
                for f in list {
                    used.extend(f.get("list").and_then(Value::as_str).map(str::to_owned));
                    filters.push(filter(f, None, (&types, &defaults), &numeric)?);
                }
            }
            (k, _) if MODEL.contains(&k) => {
                out.insert(k.to_owned(), value.clone());
            }
            (group, Value::Array(list)) => {
                used.push(group.to_owned());
                for f in list {
                    filters.push(filter(f, Some(group), (&types, &defaults), &numeric)?);
                }
            }
            (other, _) => return Err(format!("matrix_filter: no setting '{other}'")),
        }
    }
    lists::list_columns(&mut out, &types, &used);
    out.insert("filters".into(), Value::Array(filters));
    Ok(Value::Object(out))
}

/// One filter in today's form; a filter in today's form as it is.
fn filter(
    f: &Value,
    group: Option<&str>,
    types: (&Map<String, Value>, &Map<String, Value>),
    numeric: &dyn Fn(&str) -> bool,
) -> Result<Value, String> {
    let Some(object) = f.as_object() else {
        return Err("matrix_filter: a filter is a mapping".into());
    };
    let query = object.contains_key("where") || object.get("outputs").is_some_and(Value::is_object);
    let mut out = Map::new();
    if let Some(rows) = group {
        out.insert("rows".into(), json!(rows));
    }
    for (key, value) in object {
        match (key.as_str(), value) {
            ("where", Value::String(text)) if query => {
                let groups = when(text, numeric).map_err(|e| format!("{e} (in `{text}`)"))?;
                out.insert("when".into(), json!(groups));
            }
            ("outputs", Value::Object(outputs)) => {
                let list: Result<Vec<Value>, String> = (outputs.iter())
                    .map(|(name, spec)| output(name, spec, types))
                    .collect();
                out.insert("outputs".into(), Value::Array(list?));
            }
            ("rows", _) if group.is_some() => {
                return Err(format!(
                    "matrix_filter: a filter of group '{}' has no `rows`",
                    group.unwrap_or_default()
                ));
            }
            (k, v) => {
                out.insert(k.to_owned(), v.clone());
            }
        }
    }
    Ok(Value::Object(out))
}

/// An output `name: FUNCTION(…)` or `name: {is: …, settings}` in today's form.
fn output(
    name: &str,
    spec: &Value,
    (types, defaults): (&Map<String, Value>, &Map<String, Value>),
) -> Result<Value, String> {
    let (text, settings) = match spec {
        Value::String(text) => (text.as_str(), Map::new()),
        Value::Object(o) => {
            let text = o
                .get("is")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("output '{name}': `is: FUNCTION(…)`"))?;
            let mut rest = o.clone();
            rest.remove("is");
            (text, rest)
        }
        _ => {
            return Err(format!(
                "output '{name}': `FUNCTION(…)` or `{{is: FUNCTION(…), …}}`"
            ));
        }
    };
    let mut out = Map::new();
    out.insert("name".into(), json!(name));
    aggregate(text, &mut out).map_err(|e| format!("output '{name}': {e}"))?;
    if let Some(t) = types.get(name) {
        let mut seen = defaults.clone();
        seen.extend(settings.clone());
        from_type(t, &seen, &mut out).map_err(|e| format!("output '{name}': {e}"))?;
    }
    for (k, v) in settings {
        out.insert(k, v);
    }
    Ok(Value::Object(out))
}

/// `COUNT()`, `MIN(Column)`, `BOUNDED_SUM(Column, lo, hi)`, `ZSCORE(Column, $field[, SAMPLE])` …
fn aggregate(text: &str, out: &mut Map<String, Value>) -> Result<(), String> {
    let t = tokens(text)?;
    let (Some(Token::Word(f)), Some(Token::Open), Some(Token::Close)) =
        (t.first(), t.get(1), t.last())
    else {
        return Err(format!("`{text}` is no FUNCTION(…)"));
    };
    let args: Vec<&Token> = t[2..t.len() - 1]
        .iter()
        .filter(|a| **a != Token::Comma)
        .collect();
    let upper = f.to_ascii_uppercase();
    let op = op_of(&upper).ok_or_else(|| format!("no output function {upper}"))?;
    out.insert("op".into(), json!(op));
    let mut rest = args.into_iter();
    if !matches!(op, "count" | "signal" | "rows" | "lastRow" | "rowNumbers") {
        match rest.next() {
            Some(Token::Word(c)) => out.insert("column".into(), json!(c)),
            other => return Err(format!("{upper}(Column …), found {other:?}")),
        };
    }
    settings(op, &upper, (rest.next(), rest.next()), out)
}

/// The settings an output function's arguments after the column give.
fn settings(
    op: &str,
    upper: &str,
    args: (Option<&Token>, Option<&Token>),
    out: &mut Map<String, Value>,
) -> Result<(), String> {
    match (op, args.0, args.1) {
        ("boundedSum", Some(Token::Number(lo)), Some(Token::Number(hi))) => {
            out.insert("bounds".into(), json!([number(lo)?, number(hi)?]));
        }
        ("boundedSum", ..) => return Err("BOUNDED_SUM(Column, lo, hi)".into()),
        ("zscore", Some(Token::Var(field)), sample) => {
            out.insert("field".into(), json!(field));
            variance(sample, out)?;
        }
        ("stddev", sample, None) => variance(sample, out)?,
        ("text", Some(Token::Text(sep)), None) => {
            out.insert("separator".into(), json!(sep));
        }
        (_, None, None) => {}
        (_, extra, _) => return Err(format!("{upper}: unexpected {extra:?}")),
    }
    Ok(())
}

/// The aggregate of today's form an output function names.
pub(super) fn op_of(upper: &str) -> Option<&'static str> {
    Some(match upper {
        "COUNT" => "count",
        "SIGNAL" => "signal",
        "DISTINCT" => "distinct",
        "MIN" => "min",
        "MAX" => "max",
        "LAST" => "last",
        "SUM" => "sum",
        "BOUNDED_SUM" => "boundedSum",
        "MEAN" => "mean",
        "STDDEV" => "stddev",
        "ZSCORE" => "zscore",
        "TEXT" => "text",
        "ROWS" => "rows",
        "VALUES" => "values",
        "LAST_ROW" => "lastRow",
        "ROW_NUMBERS" => "rowNumbers",
        _ => return None,
    })
}

fn variance(word: Option<&Token>, out: &mut Map<String, Value>) -> Result<(), String> {
    match word {
        None => Ok(()),
        Some(Token::Word(w)) if w.eq_ignore_ascii_case("SAMPLE") => {
            out.insert("variance".into(), json!("sample"));
            Ok(())
        }
        Some(Token::Word(w)) if w.eq_ignore_ascii_case("POPULATION") => {
            out.insert("variance".into(), json!("population"));
            Ok(())
        }
        Some(other) => Err(format!("SAMPLE or POPULATION, found `{other}`")),
    }
}

fn number(text: &str) -> Result<f64, String> {
    text.parse().map_err(|_| format!("'{text}' is no number"))
}

/// `value` as canonical JSON: object keys sorted, every number a float,
/// lists in their order — two models that read the same compare equal.
pub fn canonical(value: &Value) -> String {
    fn walk(v: &Value) -> Value {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                let mut out = Map::new();
                for k in keys {
                    out.insert(k.clone(), walk(&o[k]));
                }
                Value::Object(out)
            }
            Value::Array(a) => Value::Array(a.iter().map(walk).collect()),
            Value::Number(n) => n.as_f64().map_or_else(|| v.clone(), |f| json!(f)),
            other => other.clone(),
        }
    }
    serde_json::to_string_pretty(&walk(value)).unwrap_or_default()
}

/// `defaults.output` of the model: settings every output has unless it
/// sets its own (filled in after lowering; read here for the type default).
fn output_defaults(model: &Map<String, Value>) -> Map<String, Value> {
    (model.get("defaults").and_then(|d| d.get("output")))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}
