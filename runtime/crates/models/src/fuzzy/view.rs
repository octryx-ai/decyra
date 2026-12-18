//! The rule set as a reader sees it: every input with its terms (how each
//! is written and the curve it draws), every result, and every rule as its
//! conditions and what it gives — for views and documentation. Nothing is
//! run on a case here; the curves come from the membership functions a run
//! evaluates, and the model is read as strictly as a run reads it.

use serde_json::{Map, Value, json};

use super::config::{InputVar, ListData, Model, OutputVar, Term, Unknown};
use super::shape::Shape;
use super::term;

mod outline;
mod rules;

/// The display form of a model (its includes already resolved).
pub fn view(model: &Value) -> Result<Value, String> {
    let mut object = model
        .as_object()
        .ok_or("the model is not an object")?
        .clone();
    super::plan::output_defaults(&mut object)?;
    let mut model: Model = crate::parse_config(&object)?;
    super::plan::terms_from_data(&mut model.outputs);
    let outputs: Vec<Value> = model.outputs.iter().map(output).collect();
    let inputs = (model.inputs.iter())
        .map(|i| input(i, &model.outputs).map_err(|e| format!("input '{}': {e}", i.name)))
        .collect::<Result<Vec<_>, _>>()?;
    let bases = (model.rule_bases.iter())
        .map(rules::base)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"inputs": inputs, "outputs": outputs, "ruleBases": bases}))
}

/// A setting's name as a model writes it (`WeightedAverage` → `weightedAverage`).
fn key(value: impl std::fmt::Debug) -> String {
    let text = format!("{value:?}");
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().collect::<String>() + chars.as_str()
    })
}

fn input(i: &InputVar, outputs: &[OutputVar]) -> Result<Value, String> {
    let mut out = Map::new();
    out.insert("name".into(), json!(i.name));
    if let Some(from) = &i.output {
        // The result of an earlier rule base: its terms are that result's.
        let of = outputs.iter().find(|o| &o.name == from);
        let names: Vec<Value> = (of.into_iter().flat_map(|o| &o.terms))
            .map(|t| json!({"name": t.name, "kind": "direct"}))
            .collect();
        out.insert("fromResult".into(), json!(from));
        out.insert("terms".into(), json!(names));
        return Ok(Value::Object(out));
    }
    out.insert("reads".into(), json!(i.field.as_ref().unwrap_or(&i.name)));
    out.insert("range".into(), json!(i.range));
    let categories = i.categories.as_deref();
    let declared = term::with_categories(&i.terms, categories);
    let (_, shapes) = term::shapes(&declared, categories)?;
    let drawn = match (i.range, categories) {
        (Some([lo, hi]), _) => Some((lo, hi)),
        (None, Some(_)) => None,
        (None, None) => outline::span(&shapes),
    };
    if let Some(names) = categories {
        out.insert("categories".into(), json!(names));
        if let Unknown::Default(v) = &i.unknown {
            out.insert("unknown".into(), v.clone());
        }
    } else if let Some((lo, hi)) = drawn {
        out.insert("drawn".into(), json!([lo, hi]));
    }
    let implicit = declared.len() - i.terms.len();
    let terms = input_terms(&declared, implicit, &shapes, categories, drawn);
    out.insert("terms".into(), json!(terms));
    Ok(Value::Object(out))
}

/// The terms of an input: as written, with the categories each holds for or
/// the curve it draws; the first `implicit` are the categories themselves.
fn input_terms(
    declared: &[Term],
    implicit: usize,
    shapes: &[Shape],
    categories: Option<&[String]>,
    drawn: Option<(f64, f64)>,
) -> Vec<Value> {
    (declared.iter().enumerate())
        .map(|(t, d)| {
            let mut one = written(d);
            if t < implicit {
                one.insert("category".into(), json!(true));
            }
            match (categories, drawn) {
                (Some(names), _) => one.insert("holds".into(), json!(holds(shapes, t, names))),
                (None, Some((lo, hi))) => {
                    one.insert("points".into(), json!(outline::curve(shapes, t, lo, hi)))
                }
                (None, None) => None,
            };
            Value::Object(one)
        })
        .collect()
}

/// The categories term `t` holds for (a degree above 0).
fn holds<'n>(shapes: &[Shape], t: usize, names: &'n [String]) -> Vec<&'n String> {
    (names.iter().enumerate())
        .filter(|(k, _)| {
            let index = f64::from(u32::try_from(*k).unwrap_or(u32::MAX));
            outline::degrees(shapes, index)[t] > 0.0
        })
        .map(|(_, name)| name)
        .collect()
}

/// A term as it is written: its name, the kind of its membership function
/// and that function's values.
fn written(t: &Term) -> Map<String, Value> {
    let compare = [
        ("=", t.eq),
        (">=", t.ge),
        (">", t.gt),
        ("<=", t.le),
        ("<", t.lt),
    ];
    let (kind, rest) = if let Some(p) = t.triangle {
        ("triangle", json!({"params": p}))
    } else if let Some(p) = t.trapezoid {
        ("trapezoid", json!({"params": p}))
    } else if let Some(p) = t.singleton {
        ("singleton", json!({"params": [p]}))
    } else if let Some(p) = t.shoulder_left {
        ("shoulderLeft", json!({"params": p}))
    } else if let Some(p) = t.shoulder_right {
        ("shoulderRight", json!({"params": p}))
    } else if let Some(p) = t.ramp {
        ("ramp", json!({"params": p}))
    } else if let Some(p) = t.gaussian {
        ("gaussian", json!({"params": p}))
    } else if let Some(p) = &t.points {
        ("points", json!({"params": p}))
    } else if let Some((op, Some(value))) = compare.iter().find(|(_, v)| v.is_some()) {
        ("compare", json!({"op": op, "value": value}))
    } else {
        combined(t)
    };
    let mut out = Map::new();
    out.insert("name".into(), json!(t.name));
    out.insert("kind".into(), json!(kind));
    out.extend(rest.as_object().cloned().unwrap_or_default());
    out
}

/// The kinds that name other terms or categories, the value itself, or nothing.
fn combined(t: &Term) -> (&'static str, Value) {
    if let Some(of) = &t.one_of {
        ("oneOf", json!({"of": of}))
    } else if let Some(of) = &t.not {
        ("not", json!({"of": [of]}))
    } else if let Some(of) = &t.any_of {
        ("anyOf", json!({"of": of}))
    } else if let Some(of) = &t.all_of {
        ("allOf", json!({"of": of}))
    } else if t.direct == Some(true) {
        ("direct", json!({}))
    } else {
        ("name", json!({}))
    }
}

fn output(o: &OutputVar) -> Value {
    let shapes = term::shapes(&o.terms, None).ok().map(|(_, s)| s);
    let terms: Vec<Value> = (o.terms.iter().enumerate())
        .map(|(t, d)| {
            let mut one = written(d);
            if let (Some(shapes), Some([lo, hi])) = (&shapes, o.range) {
                one.insert("points".into(), json!(outline::curve(shapes, t, lo, hi)));
            }
            Value::Object(one)
        })
        .collect();
    json!({
        "name": o.name, "method": key(o.defuzzify), "range": o.range, "terms": terms,
        "default": o.default, "scale": o.scale, "rounding": key(o.rounding),
        "type": o.kind.map(key), "clamp": o.clamp, "combine": key(o.combine),
        "threshold": o.threshold, "order": key(o.order), "degreesAs": o.degrees_as,
        "data": o.data.as_ref().map(|d| data(d, &o.terms)),
    })
}

/// A `list` result's data per term: `{columns, rows: {term: {column: value}}}`.
fn data(d: &ListData, terms: &[Term]) -> Value {
    let columns = d.names();
    let row = |cells: &Value| -> Value {
        match cells {
            Value::Array(list) => {
                let pairs = columns.iter().cloned().zip(list.iter().cloned());
                Value::Object(pairs.collect())
            }
            other => other.clone(),
        }
    };
    let rows: Map<String, Value> = match &d.rows {
        Value::Array(list) => (terms.iter().zip(list))
            .map(|(t, cells)| (t.name.clone(), row(cells)))
            .collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), row(v))).collect(),
        _ => Map::new(),
    };
    json!({"columns": columns, "rows": rows})
}
