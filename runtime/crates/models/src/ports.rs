//! What a model block reads and gives (`Ports`): the fields below its
//! inputs, its result names, and the types the model gives them. The
//! processor's blocks and the standalone `Block` share it.

use std::collections::BTreeMap;

use decyra_values::ports::Ports;
use serde_json::Value;

use crate::Fallible;
use crate::fuzzy::{Plan as FuzzyPlan, TermData};

/// `classify`: the fields below `from`, each classifier's name and type.
pub fn classify(model: &Value, from: &[String]) -> Fallible<Ports> {
    let mut ports = Ports::default();
    for (field, name) in crate::classify::fields(model)? {
        if let Some(field) = field {
            ports.read(from, &field);
        }
        ports.outputs.push(name);
    }
    for (name, ty) in crate::classify::result_types(model)? {
        if let Some(ty) = ty {
            ports.types.insert(name, ty);
        }
    }
    Ok(ports)
}

/// `matrix_filter` (its catalogues applied): the lists below `rows` (the
/// one list: `rows` itself), the fields below `from`, the outputs.
pub fn matrix_filter(model: &Value, rows: &[String], from: &[String]) -> Fallible<Ports> {
    let plan = crate::matrix_filter::Plan::parse(model)?;
    let mut ports = Ports::default();
    match plan.lists() {
        Some(names) => names.for_each(|name| ports.read(rows, name)),
        None => ports.inputs.push(rows.to_vec()),
    }
    for field in plan.fields().iter().flatten() {
        ports.read(from, field);
    }
    ports.outputs = plan.names().to_vec();
    ports.types = output_types(model);
    Ok(ports)
}

/// `fuzzy`: the fields below `from` and the result fields.
pub fn fuzzy(model: &Value, from: &[String], fired: bool) -> Fallible<Ports> {
    let plan = FuzzyPlan::parse(model)?;
    let mut ports = Ports::default();
    plan.fields()
        .iter()
        .for_each(|field| ports.read(from, field));
    results(&plan, fired, &mut ports);
    Ok(ports)
}

/// The fields of a fuzzy result (as `fuzzy::Layout` lays it out): the
/// outputs (a crisp value a float, or its declared type), the degrees
/// records of the lists, `fired`. A degrees record has a field per term; a
/// list item has `term`, `degree`, `index` and its data columns. An output
/// with a declared `type` also types its degrees and list items.
fn results(plan: &FuzzyPlan, fired: bool, ports: &mut Ports) {
    let outputs = plan.outputs().zip(plan.lists()).zip(plan.degrees_as());
    for ((((name, terms), list), also), ty) in outputs.zip(plan.value_types()) {
        ports.outputs.push(name.to_owned());
        let Some(terms) = terms else {
            // A crisp value: a decimal number unless the model says more.
            let ty = ty.unwrap_or_else(|| serde_json::json!({"type": "float"}));
            ports.types.insert(name.to_owned(), ty);
            continue;
        };
        let Some((_, _, data)) = list else {
            ports.fields.insert(name.to_owned(), terms.to_vec());
            if let Some(ty) = ty {
                ports.field_types.insert(name.to_owned(), ty);
            }
            continue;
        };
        let columns = data.map_or_default(TermData::columns);
        let item = (["term", "degree", "index"].into_iter().map(str::to_owned))
            .chain(columns.iter().map(|c| format!("data.{c}")));
        ports.items.insert(name.to_owned(), item.collect());
        ports.item_max.insert(name.to_owned(), terms.len());
        if let Some(ty) = &ty {
            ports
                .item_types
                .insert(name.to_owned(), item_types(terms, data, ty));
        }
        if let Some(also) = also {
            ports.fields.insert(also.to_owned(), terms.to_vec());
            if let Some(ty) = ty {
                ports.field_types.insert(also.to_owned(), ty);
            }
        }
    }
    let also = plan.degrees_as().flatten().map(str::to_owned);
    ports.outputs.extend(also);
    if fired {
        ports.outputs.push("fired".into());
    }
}

/// The types of a list item's fields: the term a category of the terms,
/// the degree the output's type, the index a whole number, a data column
/// its declared type or text.
fn item_types(terms: &[String], data: Option<&TermData>, ty: &Value) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::from([
        (
            "term".to_owned(),
            serde_json::json!({"type": "category", "categories": terms}),
        ),
        ("degree".to_owned(), ty.clone()),
        ("index".to_owned(), serde_json::json!({"type": "int"})),
    ]);
    if let Some(data) = data {
        for (c, declared) in data.columns().iter().zip(data.types()) {
            let text = || serde_json::json!({"type": "text"});
            out.insert(format!("data.{c}"), declared.clone().unwrap_or_else(text));
        }
    }
    out
}

/// The type of each output as a set declares one, from the model as it is
/// read: `int` with its round (truncate, `round` as halfUp) and clamp,
/// `float` with its clamp (also when the filter rounds it), `bool`, `text` for a
/// `text` output, the table type a query-form model declares for a `rows`
/// or `values` output; with `onEmpty: default` its default. An int rounded
/// otherwise, or an output without any of these, has none.
fn output_types(model: &Value) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let declared = crate::matrix_filter::query::declared_types(model);
    let Ok(model) = crate::matrix_filter::resolve(model) else {
        return out;
    };
    let outputs = (model["filters"].as_array().into_iter().flatten())
        .flat_map(|f| f["outputs"].as_array().cloned().unwrap_or_default());
    for o in outputs {
        let round = o["round"].as_str();
        let mut ty = match (o["type"].as_str(), round) {
            (Some("int"), None | Some("truncate")) => {
                serde_json::json!({"type": "int"})
            }
            (Some("int"), Some("round")) => serde_json::json!({"type": "int", "round": "halfUp"}),
            // As the model writes it: a float type does not round on store,
            // the filter already did (a decimal that receives a cut value).
            (Some("float"), _) => serde_json::json!({"type": "float"}),
            (Some("bool"), _) => serde_json::json!({"type": "bool"}),
            (None, _) if o["op"] == "text" => serde_json::json!({"type": "text"}),
            (None, _) if matches!(o["op"].as_str(), Some("rows" | "values")) => {
                match o["name"].as_str().and_then(|n| declared.get(n)) {
                    Some(table) if table["type"] == "matrix" => table.clone(),
                    _ => continue,
                }
            }
            _ => continue,
        };
        bounds(&mut ty, &o["clamp"]);
        if o["onEmpty"] == "default" && !o["default"].is_null() && ty["type"] != "matrix" {
            ty["default"] = o["default"].clone();
        }
        if let Some(name) = o["name"].as_str() {
            out.entry(name.to_owned()).or_insert(ty);
        }
    }
    out
}

/// A clamp `[min, max]` as the type's `min` and `max`; an int's as whole
/// numbers (a clamp is read as floats).
fn bounds(ty: &mut Value, clamp: &Value) {
    let Some([lo, hi]) = clamp.as_array().map(Vec::as_slice).and_then(|c| match c {
        [lo, hi] => Some([lo.clone(), hi.clone()]),
        _ => None,
    }) else {
        return;
    };
    let int = ty["type"] == "int";
    #[allow(clippy::cast_possible_truncation)]
    let whole = |v: Value| match v.as_f64() {
        Some(x) if int && x.fract() == 0.0 => Value::from(x as i64),
        _ => v,
    };
    ty["min"] = whole(lo);
    ty["max"] = whole(hi);
}
