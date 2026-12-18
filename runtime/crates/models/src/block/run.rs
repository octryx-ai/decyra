//! The parsed model of a standalone block and its value.

#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use std::collections::BTreeMap;

use crate::Dynamic;
use decyra_values::ports::Ports;
use serde_json::{Map, Value};

use super::{Documents, names};
use crate::Fallible;
use crate::classify::Classifiers;
use crate::fuzzy::{Layout, Plan as FuzzyPlan, inputs};
use crate::matrix_filter::Plan as MatrixPlan;
use crate::read::Names;
use crate::record::Record;

pub(super) enum Model {
    Classify(Classifiers),
    Matrix {
        plan: MatrixPlan,
        names: Names,
        record: Record,
    },
    Fuzzy {
        plan: FuzzyPlan,
        names: Names,
        layout: Layout,
        fired: usize,
    },
}

pub(super) fn classify(model: &Value, from: Option<&[String]>) -> Fallible<(Model, Ports)> {
    let from = from.ok_or("`from` is missing")?;
    Ok((
        Model::Classify(Classifiers::parse(model)?),
        crate::ports::classify(model, from)?,
    ))
}

pub(super) fn matrix_filter(
    model: &Value,
    rows: Option<&[String]>,
    from: Option<&[String]>,
    documents: Documents<'_>,
) -> Fallible<(Model, Ports)> {
    let rows = rows.ok_or("`rows` is missing")?;
    let mut catalogues = BTreeMap::new();
    for name in crate::catalogue::uses(model) {
        let path = format!("decyra-compiled/type-catalogs/{name}.json");
        let found = documents(&path).map_err(|_| format!("types: no type catalogue '{name}'"))?;
        let entries: Map<String, Value> = found.as_object().cloned().unwrap_or_default();
        catalogues.insert(name, entries);
    }
    let model = crate::catalogue::apply(model, &catalogues);
    let plan = MatrixPlan::parse(&model)?;
    if from.is_none() && plan.reads_from() {
        return Err("the model reads fields, so the block needs `from`".into());
    }
    let ports = crate::ports::matrix_filter(&model, rows, from.unwrap_or_default())?;
    let names = names(&plan.fields());
    let record = Record::new(plan.names().iter().map(String::as_str));
    Ok((
        Model::Matrix {
            plan,
            names,
            record,
        },
        ports,
    ))
}

pub(super) fn fuzzy(
    model: &Value,
    from: Option<&[String]>,
    fired: usize,
) -> Fallible<(Model, Ports)> {
    let from = from.ok_or("`from` is missing")?;
    let plan = FuzzyPlan::parse(model)?;
    let ports = crate::ports::fuzzy(model, from, fired > 0)?;
    let fields: Vec<Option<String>> = plan.fields().iter().cloned().map(Some).collect();
    let layout = Layout::new(&plan, fired > 0);
    Ok((
        Model::Fuzzy {
            names: names(&fields),
            layout,
            plan,
            fired,
        },
        ports,
    ))
}

impl Model {
    /// What happened inside one evaluation (see `Block::detail`).
    pub(super) fn detail(
        &self,
        from: Option<&[Dynamic]>,
        rows: Option<Dynamic>,
    ) -> Fallible<Value> {
        let records = from.unwrap_or_default();
        match self {
            Self::Classify(c) => c.detail(records),
            Self::Matrix { plan, names, .. } => {
                let vars = match from {
                    Some(records) => names.values(records)?,
                    None => vec![None; names.len()],
                };
                plan.trace(&rows.unwrap_or(Dynamic::UNIT), vars)
            }
            Self::Fuzzy { plan, names, .. } => Ok(plan.trace(&inputs(plan, names, records)?)),
        }
    }

    /// The value for the records below `from` and the rows below `rows`.
    pub(super) fn value(
        &self,
        from: Option<&[Dynamic]>,
        rows: Option<Dynamic>,
    ) -> Fallible<Dynamic> {
        let records = from.unwrap_or_default();
        match self {
            Self::Classify(c) => c.record_of(records),
            Self::Matrix {
                plan,
                names,
                record,
            } => {
                let vars = match from {
                    Some(records) => names.values(records)?,
                    None => vec![None; names.len()],
                };
                let values = plan.evaluate(&rows.unwrap_or(Dynamic::UNIT), vars)?;
                Ok(record.of_some(values.into_iter()))
            }
            Self::Fuzzy {
                plan,
                names,
                layout,
                fired,
            } => {
                let values = inputs(plan, names, records)?;
                let mut out = vec![f64::NAN; plan.width()];
                if *fired == 0 {
                    plan.evaluate(&values, &mut out);
                    return Ok(layout.record.of(layout.values(&out).into_iter()));
                }
                let fired = plan.evaluate_fired(&values, &mut out, *fired);
                let fired = fired_rows(fired);
                let values = layout.values(&out).into_iter();
                Ok(layout.record.of(values.chain([Dynamic::from_array(fired)])))
            }
        }
    }
}

fn fired_rows(fired: Vec<(String, f64)>) -> Vec<Dynamic> {
    #[cfg(not(feature = "legacy-rhai"))]
    let fired = fired
        .into_iter()
        .map(|(rule, degree)| {
            let mut item = decyra_values::native::Record::default();
            item.set("degree", Dynamic::Float(degree));
            item.set("rule", Dynamic::from(rule.as_str()));
            Dynamic::Record(item)
        })
        .collect();
    #[cfg(feature = "legacy-rhai")]
    let fired: rhai::Array = (fired.into_iter())
        .map(|(rule, degree)| {
            let mut map = rhai::Map::new();
            map.insert("rule".into(), rule.into());
            map.insert("degree".into(), Dynamic::from_float(degree));
            Dynamic::from_map(map)
        })
        .collect();
    fired
}
