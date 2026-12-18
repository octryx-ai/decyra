//! A canonical rule body (canonical form v1 of the authoring system) as a
//! rule of the evaluator, mapped as the producer's own evaluator adapter maps
//! it: technical names, the first value of an action, exact integral scores.

use canonical_rule_engine::{
    Action, CompositeMode, Condition, ConditionExpression, ConditionTerm, ConditionValue,
    NumberRange, Operator, Rule, Score,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct Body {
    v: u32,
    name: Option<String>,
    number: Option<i32>,
    active: bool,
    #[serde(default)]
    conditions: Vec<CanonicalCondition>,
    #[serde(default)]
    actions: Vec<CanonicalAction>,
    #[serde(default)]
    scores: Vec<CanonicalScore>,
}

#[derive(Deserialize)]
struct Variable {
    #[serde(rename = "techName")]
    tech_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CanonicalCondition {
    variable: Option<Variable>,
    operator: Option<String>,
    matches_when_absent: bool,
    value: Option<Value>,
}

#[derive(Deserialize)]
struct CanonicalAction {
    variable: Option<Variable>,
    value: Option<Value>,
}

#[derive(Deserialize)]
struct CanonicalScore {
    variable: Option<Variable>,
    score: Option<String>,
}

fn tech_name(variable: Option<Variable>, what: &str) -> Result<String, String> {
    variable
        .and_then(|v| v.tech_name)
        .ok_or_else(|| format!("{what} has no technical variable"))
}

fn operator(name: &str) -> Result<Operator, String> {
    serde_json::from_value(Value::String(name.to_owned()))
        .map_err(|_| format!("unknown operator '{name}'"))
}

fn strings(value: &Value, key: &str, field: Option<&str>) -> Vec<String> {
    let items = value.get(key).and_then(Value::as_array);
    let text = |v: &Value| {
        field
            .map_or(Some(v), |f| v.get(f))?
            .as_str()
            .map(str::to_owned)
    };
    items.map_or_else(Vec::new, |a| a.iter().filter_map(text).collect())
}

/// Number ranges; bounds are exact decimals as text, `null` for open.
fn ranges(value: &Value) -> Vec<NumberRange> {
    let bound = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).map(str::to_owned);
    let ranges = value.get("ranges").and_then(Value::as_array);
    ranges.map_or_else(Vec::new, |ranges| {
        ranges
            .iter()
            .map(|r| NumberRange {
                low: bound(r, "low"),
                high: bound(r, "high"),
            })
            .collect()
    })
}

/// A condition value; `null` is an operator without a value.
fn value(value: Option<&Value>) -> Result<ConditionValue, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(ConditionValue::None);
    };
    Ok(match value.get("kind").and_then(Value::as_str) {
        Some("text") => ConditionValue::Text {
            values: strings(value, "values", None),
        },
        Some("number") => ConditionValue::Number {
            ranges: ranges(value),
        },
        Some("option" | "list") => ConditionValue::Entries {
            values: strings(value, "entries", Some("techValue")),
        },
        Some("listRef") => {
            let id = value.get("listId").and_then(Value::as_u64);
            ConditionValue::ListRef {
                list_id: id.ok_or("a list reference needs a non-negative listId")?,
            }
        }
        other => return Err(format!("unsupported value kind {other:?}")),
    })
}

fn condition(c: CanonicalCondition) -> Result<Condition, String> {
    let variable = tech_name(c.variable, "a condition")?;
    let value_json = c.value.as_ref();
    let expression = if value_json.and_then(|v| v.get("kind")) == Some(&Value::from("composite")) {
        let v = value_json.unwrap_or(&Value::Null);
        let terms = v
            .get("terms")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        ConditionExpression::Composite {
            mode: if v.get("all") == Some(&Value::Bool(true)) {
                CompositeMode::All
            } else {
                CompositeMode::Any
            },
            terms: terms
                .iter()
                .map(|t| {
                    let name = t
                        .get("operator")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Ok(ConditionTerm {
                        operator: operator(name)?,
                        value: value(t.get("value"))?,
                    })
                })
                .collect::<Result<_, String>>()?,
        }
    } else {
        ConditionExpression::Compare {
            operator: operator(c.operator.as_deref().unwrap_or_default())?,
            value: value(value_json)?,
        }
    };
    Ok(Condition {
        variable,
        matches_when_absent: c.matches_when_absent,
        expression,
    })
}

/// The text an action writes: the first entry, text or lower bound.
fn action_value(value: Option<&Value>) -> Option<String> {
    let value = value?;
    let first = |key: &str| value.get(key)?.as_array()?.first().cloned();
    match value.get("kind")?.as_str()? {
        "option" | "list" => first("entries")?
            .get("techValue")?
            .as_str()
            .map(str::to_owned),
        "text" => first("values")?.as_str().map(str::to_owned),
        "number" => first("ranges")?.get("low")?.as_str().map(str::to_owned),
        _ => None,
    }
}

/// The evaluator's rule for one canonical body.
pub(crate) fn rule(content: &str) -> Result<Rule, String> {
    let body: Body = serde_json::from_str(content).map_err(|e| format!("rule body: {e}"))?;
    if body.v != 1 {
        return Err(format!("canonical form v{} is not supported", body.v));
    }
    let actions = body
        .actions
        .into_iter()
        .map(|a| {
            Ok(Action {
                value: action_value(a.value.as_ref()),
                variable: tech_name(a.variable, "an action")?,
            })
        })
        .collect::<Result<_, String>>()?;
    let scores = body
        .scores
        .into_iter()
        .map(|s| {
            let points = s.score.as_deref().and_then(|p| p.parse().ok());
            Ok(Score {
                points: points.ok_or("a score is not an exact 64-bit integer")?,
                variable: tech_name(s.variable, "a score")?,
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Rule {
        name: body.name,
        number: body.number,
        active: body.active,
        conditions: body
            .conditions
            .into_iter()
            .map(condition)
            .collect::<Result<_, _>>()?,
        actions,
        scores,
    })
}
