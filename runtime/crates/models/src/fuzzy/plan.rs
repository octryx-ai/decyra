//! The compiled model: variables, terms and rules as flat index arrays, so
//! an evaluation touches no names and allocates nothing.

use std::ops::Range;

use super::config::{
    Aggregation, And, Combine, Defuzzify, Implication, Model, Or, Rounding, Weighting,
};
use super::shape::Shape;
use super::value::{ListSpec, TermData};

/// The bit of a literal that reads `IS NOT`.
pub const NOT: u32 = 1 << 31;

/// The compiled model of a `fuzzy` step.
pub struct Plan {
    /// The names read from the step's records, in order, and the input
    /// variable of each.
    pub fields: Vec<String>,
    pub field_vars: Vec<usize>,
    pub inputs: Vec<InVar>,
    pub outputs: Vec<OutVar>,
    /// In evaluation order (every setter of an output before its readers).
    pub bases: Vec<Base>,
    /// The number of input terms (degrees), output terms (activations)
    /// and output slots (one per crisp output, one per term of a
    /// `degrees` output).
    pub degrees: usize,
    pub acts: usize,
    pub width: usize,
    /// Literals of conjunctive rules: a degree index, maybe with `NOT`.
    pub lits: Vec<u32>,
    pub code: Vec<Instr>,
    pub rules: Vec<CRule>,
    /// Activation indices of the rules' consequents, and their weights.
    pub thens: Vec<u32>,
    pub weights: Vec<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Field(usize),
    /// The crisp value of an output (its index).
    Output(usize),
    /// The term degrees of a `degrees` output (its index).
    Degrees(usize),
}

pub struct InVar {
    pub name: String,
    pub source: Source,
    pub range: Option<(f64, f64)>,
    pub clamp: bool,
    /// The code range and rounding the value is mapped onto.
    pub quantize: Option<(f64, f64, Rounding)>,
    pub categories: Option<Vec<String>>,
    /// The index an unknown category counts as (NaN: missing).
    pub unknown: f64,
    pub shapes: Vec<Shape>,
    pub terms: Vec<String>,
    pub offset: usize,
    /// The terms some rule reads (directly or through another term),
    /// ascending; only these are computed.
    pub used: Vec<usize>,
}

pub struct OutVar {
    pub name: String,
    pub terms: Vec<String>,
    pub offset: usize,
    /// The first of its slots in the evaluation's outputs.
    pub slot: usize,
    pub method: Defuzzify,
    /// The grid points of the range and each term's degree at them
    /// (term-major); empty for the weighted average and degrees.
    pub xs: Vec<f64>,
    pub grid: Vec<f64>,
    pub peaks: Vec<f64>,
    /// NaN: the output is missing when no rule fires.
    pub default: f64,
    pub scale: f64,
    pub rounding: Rounding,
    /// The declared type of the value (`int`: without `rounding` truncated).
    pub kind: Option<super::config::NumberType>,
    /// `[min, max]` the stored value is moved into.
    pub clamp: Option<(f64, f64)>,
    pub combine: Combine,
    /// `list`: the threshold and whether to order by degree.
    pub list: Option<(f64, bool)>,
    /// `list`: the data per term.
    pub data: Option<TermData>,
    /// `list`: the name its term degrees are also given under.
    pub degrees_as: Option<String>,
    pub implication: Implication,
    pub aggregation: Aggregation,
    /// The rule bases that set it (declared indices).
    pub setters: Vec<usize>,
}

/// Postfix code of a general condition.
#[derive(Clone, Copy, Debug)]
pub enum Instr {
    Lit(u32),
    And,
    Or,
    Not,
}

pub struct CRule {
    /// Literals (`lits`) of a conjunction, else code (`code`).
    pub conj: bool,
    pub body: Range<u32>,
    /// Consequents (`thens`, `weights`).
    pub then: Range<u32>,
}

pub struct Base {
    pub name: String,
    /// Its position among the rule bases as declared.
    pub declared: usize,
    pub and: And,
    pub or: Or,
    pub aggregation: Aggregation,
    pub weighting: Weighting,
    pub rules: Range<usize>,
    /// Input variables fed by an output, fuzzified just before this base.
    pub fuzzify: Vec<usize>,
    /// The outputs it sets, and those it is the last setter of.
    pub outputs: Vec<usize>,
    pub finish: Vec<usize>,
    /// An output needs every fired `(term, degree)` pair (`defuzz::per_rule`).
    pub pairs: bool,
}

impl Plan {
    /// Compiles a model; every problem is an error with its place.
    pub fn parse(model: &serde_json::Value) -> Result<Self, String> {
        let mut object = model
            .as_object()
            .ok_or("the model is not an object")?
            .clone();
        output_defaults(&mut object)?;
        let mut model: Model = crate::parse_config(&object)?;
        terms_from_data(&mut model.outputs);
        let mut plan = Self {
            fields: Vec::new(),
            field_vars: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            bases: Vec::new(),
            degrees: 0,
            acts: 0,
            width: 0,
            lits: Vec::new(),
            code: Vec::new(),
            rules: Vec::new(),
            thens: Vec::new(),
            weights: Vec::new(),
        };
        super::vars::outputs(&mut plan, &model.outputs)?;
        super::vars::inputs(&mut plan, &model.inputs)?;
        super::compile::rule_bases(&mut plan, &model.rule_bases)?;
        super::vars::mark_used(&mut plan);
        Ok(plan)
    }

    /// The names read from the step's records, in order.
    pub fn fields(&self) -> &[String] {
        &self.fields
    }

    /// The categories of field `f`, when it is read as a category, and
    /// the index an unknown one counts as (NaN: missing).
    pub fn categories(&self, f: usize) -> Option<(&[String], f64)> {
        let var = &self.inputs[self.field_vars[f]];
        var.categories.as_deref().map(|c| (c, var.unknown))
    }

    /// The number of output slots `evaluate` fills.
    pub fn width(&self) -> usize {
        self.width
    }

    /// The output variables in declared order: name, and for a `degrees`
    /// or `list` output its term names (one slot each), else `None` (one
    /// slot).
    pub fn outputs(&self) -> impl Iterator<Item = (&str, Option<&[String]>)> {
        (self.outputs.iter()).map(|o| {
            let terms = o.method.is_degrees().then_some(o.terms.as_slice());
            (o.name.as_str(), terms)
        })
    }

    /// For each output: its `list` threshold, whether it is ordered by
    /// degree and its data, else `None`.
    pub fn lists(&self) -> impl Iterator<Item = Option<ListSpec<'_>>> {
        (self.outputs.iter()).map(|o| o.list.map(|(t, d)| (t, d, o.data.as_ref())))
    }

    /// For each output: the type its value (a crisp value, each degree)
    /// is stored as, as a set declares one (`{type, min, max}`), when the
    /// model says `type`.
    pub fn value_types(&self) -> impl Iterator<Item = Option<serde_json::Value>> {
        self.outputs.iter().map(|o| {
            let kind = match o.kind? {
                super::config::NumberType::Int => "int",
                super::config::NumberType::Float => "float",
            };
            let mut ty = serde_json::json!({"type": kind});
            if let Some((lo, hi)) = o.clamp {
                (ty["min"], ty["max"]) = (lo.into(), hi.into());
            }
            Some(ty)
        })
    }

    /// For each output: the name its term degrees are also given under.
    pub fn degrees_as(&self) -> impl Iterator<Item = Option<&str>> {
        self.outputs.iter().map(|o| o.degrees_as.as_deref())
    }

    /// The bytes the plan holds (its own and its arrays').
    pub fn bytes(&self) -> usize {
        use std::mem::{size_of, size_of_val};
        let names =
            |v: &[String]| -> usize { v.iter().map(|s| s.capacity() + size_of::<String>()).sum() };
        let ins: usize = (self.inputs.iter())
            .map(|i| {
                size_of::<InVar>()
                    + size_of_val(i.shapes.as_slice())
                    + names(&i.terms)
                    + 8 * i.used.len()
            })
            .sum();
        let outs: usize = (self.outputs.iter())
            .map(|o| {
                size_of::<OutVar>()
                    + 8 * (o.xs.len() + o.grid.len() + o.peaks.len())
                    + names(&o.terms)
            })
            .sum();
        size_of::<Self>()
            + names(&self.fields)
            + 8 * self.field_vars.len()
            + ins
            + outs
            + self.bases.len() * size_of::<Base>()
            + 4 * (self.lits.len() + self.thens.len())
            + 8 * self.weights.len()
            + size_of_val(self.code.as_slice())
            + size_of_val(self.rules.as_slice())
    }
}

/// A `list` output without `terms` whose `data.rows` is an object by term
/// name: its terms are the keys, in order.
pub(super) fn terms_from_data(outputs: &mut [super::config::OutputVar]) {
    for o in outputs.iter_mut().filter(|o| o.terms.is_empty()) {
        if let Some(serde_json::Value::Object(rows)) = o.data.as_ref().map(|d| &d.rows) {
            let names = rows.keys().map(|k| super::config::Term::named(k.clone()));
            o.terms = names.collect();
        }
    }
}

/// `defaults: {output: {…}}`: settings every output shares (in the list or
/// the map form); an output's own keys win.
pub(super) fn output_defaults(
    model: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    use serde_json::Value;
    let Some(defaults) = model.remove("defaults") else {
        return Ok(());
    };
    let Value::Object(mut defaults) = defaults else {
        return Err("`defaults` is a map with `output`".into());
    };
    let output = match defaults.remove("output") {
        Some(Value::Object(o)) => o,
        None => serde_json::Map::new(),
        Some(_) => return Err("`defaults.output` is a map of output settings".into()),
    };
    if let Some(other) = defaults.keys().next() {
        return Err(format!("`defaults` has `output`, not '{other}'"));
    }
    let outputs: Vec<&mut Value> = match model.get_mut("outputs") {
        Some(Value::Array(list)) => list.iter_mut().collect(),
        Some(Value::Object(map)) => map.values_mut().collect(),
        _ => Vec::new(),
    };
    for o in outputs.into_iter().filter_map(Value::as_object_mut) {
        for (k, v) in &output {
            o.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Ok(())
}
