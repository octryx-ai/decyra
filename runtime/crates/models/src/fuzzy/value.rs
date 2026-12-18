//! The step's value from an evaluation: the inputs read from the records
//! (categories by name or position), and the outputs as a record — a
//! number, a record of term degrees, or a list of the terms that passed
//! with their data.

#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use crate::{Dynamic, ImmutableString};
use serde_json::Value;

use super::Plan;
use super::config::ListData;
use crate::Fallible;
use crate::read::{self, Names};
use crate::record::Record;

/// The value's shape: a record of the outputs (a `degrees` output is a
/// record of its terms, a `list` output a list), the term degrees of the
/// `list` outputs with `degreesAs`, and `fired` when asked for.
pub struct Layout {
    pub record: Record,
    outputs: Vec<Out>,
}

enum Out {
    Number,
    Degrees(Record),
    /// The list, and the record of all its degrees for `degreesAs`.
    List(List, Option<Record>),
}

impl Layout {
    pub fn new(plan: &Plan, fired: bool) -> Self {
        let mut names: Vec<&str> = plan.outputs().map(|(name, _)| name).collect();
        names.extend(plan.degrees_as().flatten());
        if fired {
            names.push("fired");
        }
        let outputs = (plan.outputs().zip(plan.lists()).zip(plan.degrees_as()))
            .map(|(((_, terms), list), also)| match (terms, list) {
                (Some(terms), Some(spec)) => {
                    let degrees = also.map(|_| Record::new(terms.iter().map(String::as_str)));
                    Out::List(List::new(terms, spec), degrees)
                }
                (Some(terms), None) => Out::Degrees(Record::new(terms.iter().map(String::as_str))),
                (None, _) => Out::Number,
            })
            .collect();
        Self {
            record: Record::new(names.into_iter()),
            outputs,
        }
    }

    /// The outputs' values from the evaluation's slots, then the degrees
    /// of the `degreesAs` lists.
    pub fn values(&self, out: &[f64]) -> Vec<Dynamic> {
        let (mut at, mut also) = (0, Vec::new());
        let mut values: Vec<Dynamic> = (self.outputs.iter())
            .map(|o| {
                let n = match o {
                    Out::Number => 1,
                    Out::Degrees(r) => r.len(),
                    Out::List(l, _) => l.terms.len(),
                };
                at += n;
                let slots = &out[at - n..at];
                match o {
                    Out::Number => Dynamic::from_float(slots[0]),
                    Out::Degrees(record) => record.floats(slots),
                    Out::List(list, degrees) => {
                        also.extend(degrees.as_ref().map(|r| r.floats(slots)));
                        list.of(slots)
                    }
                }
            })
            .collect();
        values.append(&mut also);
        values
    }
}

/// The fields' values as numbers: Python's `float()`; a category as its
/// index (by name or position), an unknown one as the input's `unknown`.
pub fn inputs(plan: &Plan, names: &Names, records: &[Dynamic]) -> Fallible<Vec<f64>> {
    let values = names.values(records)?;
    (values.iter().enumerate())
        .map(|(f, v)| {
            let Some(v) = v else { return Ok(f64::NAN) };
            let at = |e: String| format!("'{}': {e}", plan.fields()[f]);
            let Some((categories, unknown)) = plan.categories(f) else {
                return read::float_of(v).map_err(at);
            };
            if let Some(name) = crate::string_value(v) {
                let k = categories.iter().position(|c| c.as_str() == name.as_str());
                return Ok(k.map_or(unknown, position));
            }
            let k = read::float_of(v).map_err(at)?;
            #[allow(clippy::cast_precision_loss)]
            let known = k.fract() == 0.0 && (0.0..categories.len() as f64).contains(&k);
            Ok(if known || unknown.is_nan() {
                k
            } else {
                unknown
            })
        })
        .collect()
}

fn position(k: usize) -> f64 {
    f64::from(u32::try_from(k).unwrap_or(u32::MAX))
}

/// The data of a `list` output: a record per term (all columns absent for
/// a term without a row).
pub struct TermData {
    columns: Vec<String>,
    rows: Vec<Dynamic>,
    /// Per column the type its declaration gives (none for a bare name).
    types: Vec<Option<serde_json::Value>>,
}

impl TermData {
    /// The data of `d` for an output's `terms`, checked strictly.
    pub fn new(d: &ListData, terms: &[String]) -> Result<Self, String> {
        let names = d.names();
        let twice =
            (names.iter().enumerate()).find(|(k, c)| c.is_empty() || names[..*k].contains(c));
        if let Some((_, c)) = twice {
            return Err(format!("data: column '{c}' is empty or not unique"));
        }
        let columns = Record::new(names.iter().map(String::as_str));
        let mut rows: Vec<Option<&Value>> = vec![None; terms.len()];
        match &d.rows {
            Value::Array(items) if items.len() <= terms.len() => {
                (rows.iter_mut().zip(items)).for_each(|(r, v)| *r = Some(v));
            }
            Value::Array(_) => return Err("data: more rows than terms".into()),
            Value::Object(map) => {
                for (name, v) in map {
                    let t = (terms.iter().position(|t| t == name))
                        .ok_or_else(|| format!("data: '{name}' is no term of the output"))?;
                    rows[t] = Some(v);
                }
            }
            _ => return Err("data: `rows` is a list or an object".into()),
        }
        let rows = (rows.iter().zip(terms))
            .map(|(r, t)| row(&names, &columns, *r).map_err(|e| format!("data '{t}': {e}")))
            .collect::<Result<_, _>>()?;
        let types = d
            .columns
            .iter()
            .map(super::config::ListColumn::ty)
            .collect();
        Ok(Self {
            columns: names,
            rows,
            types,
        })
    }

    /// The names of its columns, in order.
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Per column its declared type, if any.
    pub fn types(&self) -> &[Option<serde_json::Value>] {
        &self.types
    }
}

/// One term's data as a record.
fn row(names: &[String], columns: &Record, row: Option<&Value>) -> Result<Dynamic, String> {
    #[cfg(not(feature = "legacy-rhai"))]
    let dynamic = |v: &Value| Ok::<_, String>(Dynamic::from(v));
    #[cfg(feature = "legacy-rhai")]
    let dynamic = |v: &Value| rhai::serde::to_dynamic(v).map_err(|e| e.to_string());
    let mut values: Vec<Option<Dynamic>> = vec![None; names.len()];
    match row {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) if items.len() == names.len() => {
            for (slot, v) in values.iter_mut().zip(items) {
                *slot = Some(dynamic(v)?);
            }
        }
        Some(Value::Array(_)) => return Err("one value per column".into()),
        Some(Value::Object(map)) => {
            for (name, v) in map {
                let c = (names.iter().position(|n| n == name))
                    .ok_or_else(|| format!("'{name}' is no column"))?;
                values[c] = Some(dynamic(v)?);
            }
        }
        Some(_) => return Err("a row is a list, an object or null".into()),
    }
    Ok(columns.of_some(values.into_iter()))
}

/// A `list` output's switches: threshold, by degree, data.
pub type ListSpec<'p> = (f64, bool, Option<&'p TermData>);

/// A `list` output: the terms at or above the threshold as
/// `{term, degree, index}` (and `data`), by index or by degree.
struct List {
    terms: Vec<ImmutableString>,
    item: Record,
    threshold: f64,
    by_degree: bool,
    data: Option<Vec<Dynamic>>,
}

impl List {
    fn new(terms: &[String], (threshold, by_degree, data): ListSpec<'_>) -> Self {
        let mut fields = vec!["term", "degree", "index"];
        if data.is_some() {
            fields.push("data");
        }
        Self {
            terms: terms.iter().map(|t| t.as_str().into()).collect(),
            item: Record::new(fields.into_iter()),
            threshold,
            by_degree,
            data: data.map(|d| d.rows.clone()),
        }
    }

    fn of(&self, degrees: &[f64]) -> Dynamic {
        let mut listed: Vec<usize> = (0..degrees.len())
            .filter(|&t| degrees[t] > 0.0 && degrees[t] >= self.threshold)
            .collect();
        if self.by_degree {
            listed.sort_by(|&a, &b| degrees[b].total_cmp(&degrees[a]).then(a.cmp(&b)));
        }
        let items = listed.into_iter().map(|t| {
            let index = Dynamic::from_int(i64::try_from(t).unwrap_or(i64::MAX));
            let values = [
                self.terms[t].clone().into(),
                Dynamic::from_float(degrees[t]),
                index,
            ];
            let data = self.data.as_ref().map(|d| d[t].clone());
            self.item.of(values.into_iter().chain(data))
        });
        Dynamic::from_array(items.collect())
    }
}
