use super::TypeDef;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use decyra_values::as_array;
use decyra_values::matrix::{Matrix, MatrixSpec};
use rhai::{Dynamic, Engine, INT};

use serde_json::json;

use crate::registry::Ty;
use crate::translate::string;

/// The variable that holds the compiled types while a set runs.
pub const VAR: &str = "formula_types";
/// The local of a set that holds them (`roots.rs`).
const LOCAL: &str = "f_types";

#[derive(Clone, Copy)]
pub enum Slot {
    Scalar(INT),
    Matrix(INT),
}

/// The compiled types; held by the node, given to each run (a clone
/// shares them).
#[derive(Clone, Default)]
pub struct Types(Arc<Inner>);

#[derive(Default)]
struct Inner {
    scalars: Option<MatrixSpec>,
    matrices: Vec<MatrixSpec>,
    slots: BTreeMap<String, Slot>,
    /// Floats without bounds: storing a float there changes nothing.
    plain: BTreeSet<String>,
    /// What a name holds, for the translator: type, always a float.
    kinds: BTreeMap<String, (Ty, bool)>,
}

impl Types {
    pub fn compile(defs: &BTreeMap<String, TypeDef>) -> Result<Self, String> {
        let mut types = Inner::default();
        let mut columns = Vec::new();
        for (name, def) in defs {
            let slot = match def.kind.as_str() {
                "matrix" => {
                    let spec = def.spec.as_ref().ok_or_else(|| {
                        format!("type of '{name}': a matrix needs its column table in `spec`")
                    })?;
                    let spec =
                        MatrixSpec::parse(spec).map_err(|e| format!("type of '{name}': {e}"))?;
                    types.matrices.push(spec);
                    Slot::Matrix(index(types.matrices.len()))
                }
                "datetime" | "date" => {
                    return Err(format!(
                        "type of '{name}': {} is not supported yet",
                        def.kind
                    ));
                }
                kind => {
                    if kind == "float" && def.min.is_none() && def.max.is_none() {
                        types.plain.insert(name.clone());
                    }
                    columns.push(
                        json!({"name": name, "type": kind, "min": def.min, "max": def.max,
                        "round": def.round, "categories": def.categories, "default": def.default}),
                    );
                    Slot::Scalar(index(columns.len()))
                }
            };
            types.slots.insert(name.clone(), slot);
            types.kinds.insert(name.clone(), kind_of(&def.kind));
        }
        if !columns.is_empty() {
            let spec = MatrixSpec::parse(&json!({"columns": columns}))
                .map_err(|e| e.replace("matrix column", "type of"))?;
            types.scalars = Some(spec);
        }
        Ok(Self(Arc::new(types)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.slots.is_empty()
    }

    /// The declared names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.0.slots.keys()
    }

    /// `rhai` stored as `name`'s type; as it is for an untyped name, and
    /// for a value always a float (`float`) in an unbounded float.
    pub fn store(&self, name: &str, rhai: &str, float: bool) -> String {
        match self.0.slots.get(name) {
            None => rhai.to_owned(),
            Some(_) if float && self.0.plain.contains(name) => rhai.to_owned(),
            Some(Slot::Scalar(i)) => format!("formula_store({LOCAL}, {i}, {rhai})"),
            Some(Slot::Matrix(i)) => format!("formula_conform({LOCAL}, {i}, {rhai})"),
        }
    }

    /// The Rhai value a variable starts with: its type's default, blank
    /// when untyped.
    pub fn initial(&self, name: &str) -> String {
        match (self.0.slots.get(name), &self.0.scalars) {
            (Some(Slot::Scalar(i)), Some(spec)) => {
                let default = usize::try_from(*i).map(|i| spec.default_value(i)).ok();
                default
                    .and_then(|d| literal(&d))
                    .unwrap_or_else(|| format!("formula_default({LOCAL}, {i})"))
            }
            (Some(Slot::Matrix(i)), _) => format!("formula_empty({LOCAL}, {i})"),
            _ => "()".into(),
        }
    }

    /// The statement that binds the types to the set's local.
    pub fn prelude(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        format!("let {LOCAL} = {VAR}; ")
    }

    /// The static type of a name, and whether it is always a float.
    pub fn kind(&self, name: &str) -> (Ty, bool) {
        self.0.kinds.get(name).copied().unwrap_or((Ty::Any, false))
    }

    /// Whether `name` has a declared type.
    pub fn has(&self, name: &str) -> bool {
        self.0.slots.contains_key(name)
    }

    pub fn is_matrix(&self, name: &str) -> bool {
        matches!(self.0.slots.get(name), Some(Slot::Matrix(_)))
    }
}

/// Stored numbers are floats (`to_int_in`, `to_num_in`).
fn kind_of(kind: &str) -> (Ty, bool) {
    match kind {
        "int" | "float" => (Ty::Number, true),
        "text" | "category" => (Ty::Text, false),
        "bool" => (Ty::Boolean, false),
        "matrix" => (Ty::Matrix, false),
        _ => (Ty::Any, false),
    }
}

fn index(len: usize) -> INT {
    INT::try_from(len - 1).unwrap_or(INT::MAX)
}

/// A Rhai literal for a simple default; `None` for values that have none.
fn literal(d: &Dynamic) -> Option<String> {
    if let Ok(b) = d.as_bool() {
        return Some(b.to_string());
    }
    if let Some(s) = d.read_lock::<rhai::ImmutableString>() {
        return Some(string(&s));
    }
    let x = d.as_float().ok()?;
    (x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15).then(|| format!("{x:.1}"))
}

fn slot<T>(list: &[T], i: INT) -> Result<&T, Box<rhai::EvalAltResult>> {
    usize::try_from(i)
        .ok()
        .and_then(|i| list.get(i))
        .ok_or_else(|| "formula: unknown type slot".into())
}

fn column(t: &Types, i: INT) -> Result<(&MatrixSpec, usize), Box<rhai::EvalAltResult>> {
    let spec = t.0.scalars.as_ref().ok_or("formula: no scalar types")?;
    Ok((
        spec,
        usize::try_from(i).map_err(|_| "formula: unknown type slot")?,
    ))
}

/// `value` as a matrix of `spec`: the same matrix when it has it, else its
/// rows (or the rows of a list) stored anew. A row is a list by column
/// position or a record by column name; any other list item is a one-cell
/// row, as in a field map.
fn conform(spec: &MatrixSpec, value: &Dynamic) -> Matrix {
    if let Some(m) = value.read_lock::<Matrix>() {
        if m.spec().same(spec) {
            return m.clone();
        }
        return Matrix::of_rows(spec.clone(), m.rows());
    }
    let mut m = Matrix::new(spec.clone());
    for row in as_array(value).unwrap_or_default() {
        if !m.push_record(&row) {
            match as_array(&row) {
                Some(cells) => m.push(&cells),
                None => m.push(std::slice::from_ref(&row)),
            }
        }
    }
    m
}

pub fn register(engine: &mut Engine) {
    engine
        .register_type_with_name::<Types>("formula_types")
        .register_fn("formula_store", |t: &mut Types, i: INT, v: Dynamic| {
            let (spec, col) = column(t, i)?;
            Ok::<_, Box<rhai::EvalAltResult>>(spec.store(col, &v))
        })
        .register_fn("formula_default", |t: &mut Types, i: INT| {
            let (spec, col) = column(t, i)?;
            Ok::<_, Box<rhai::EvalAltResult>>(spec.default_value(col))
        })
        .register_fn("formula_conform", |t: &mut Types, i: INT, v: Dynamic| {
            Ok::<_, Box<rhai::EvalAltResult>>(conform(slot(&t.0.matrices, i)?, &v))
        })
        .register_fn("formula_empty", |t: &mut Types, i: INT| {
            Ok::<_, Box<rhai::EvalAltResult>>(Matrix::new(slot(&t.0.matrices, i)?.clone()))
        });
}
