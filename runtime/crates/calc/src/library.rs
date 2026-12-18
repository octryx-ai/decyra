//! Library functions of a bundle: every `formulas/*.json` (or `.yaml`,
//! `.yml`) file declares
//! functions with the registry's metadata and an implementation (a formula
//! over the parameters, a Rhai body, or a block of the bundle). They join
//! the type check, the catalog and the docs of that bundle; a name that a
//! platform function or another library already has does not load.

use serde::Deserialize;
use serde_json::Value;

use crate::mode::{Compare, Divide, Mode, Numbers};
use crate::registry::{self, Arity, Example, Function, Origin, Param, Ty};

mod definitions;
pub use definitions::definitions;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    library: String,
    version: String,
    functions: Vec<Def>,
    /// The unit a file's functions belong to (a `functions.yaml` beside a
    /// `calc.yaml`): they are visible only to that unit, shadowing a project
    /// function of the same name there. Absent for a project library.
    #[serde(default)]
    unit: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Def {
    name: String,
    #[serde(default = "library")]
    category: String,
    #[serde(default)]
    params: Vec<ParamDef>,
    #[serde(default = "any")]
    returns: String,
    #[serde(default)]
    blank: String,
    description: String,
    #[serde(default)]
    examples: Vec<ExampleDef>,
    /// The saved cases that call it, in place of (or beside) an example.
    #[serde(default)]
    tests: crate::coverage::OneOrMany,
    #[serde(default)]
    formula: Option<String>,
    #[serde(default)]
    rhai: Option<String>,
    #[serde(default)]
    block: Option<String>,
    /// A formula set over the parameters (list form) and the names it gives.
    #[serde(default)]
    set: Option<Value>,
    #[serde(default)]
    outputs: Option<Vec<String>>,
    /// The mode of a formula body, as a formula step's (default strict).
    #[serde(default)]
    numbers: Option<Numbers>,
    #[serde(default)]
    compare: Option<Compare>,
    #[serde(default, rename = "divideByZero")]
    divide_by_zero: Option<Divide>,
    /// The body runs in the mode of the step that calls it.
    #[serde(default, rename = "callerMode")]
    caller_mode: bool,
    /// How deep the body may nest, 2 to 256, as a formula step's.
    #[serde(default, rename = "maxExprDepth")]
    max_expr_depth: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamDef {
    name: String,
    #[serde(rename = "type", default = "any")]
    ty: String,
    #[serde(default)]
    optional: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExampleDef {
    formula: String,
    result: Value,
}

fn library() -> String {
    "library".into()
}

fn any() -> String {
    "any".into()
}

pub use crate::is_library;

/// The functions of the library files (`path`, text).
pub fn load<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<Vec<Function>, String> {
    let mut all: Vec<Function> = Vec::new();
    for (path, text) in files.into_iter().filter(|(p, _)| is_library(p)) {
        let file: File = decyra_model::data_file::parse(path, text)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
            .map_err(|e| format!("formula library '{path}': {e}"))?;
        for def in file.functions {
            let mut f = function(def, &file.library, &file.version)
                .map_err(|e| format!("formula library '{path}': {e}"))?;
            f.scope.clone_from(&file.unit);
            if registry::find(&f.name).is_some() {
                return Err(format!(
                    "formula library '{path}': {} is a platform function",
                    f.name
                ));
            }
            // A name may be a project function and a unit's own, but not twice
            // in the same scope (two project libraries, or one unit's files).
            if all.iter().any(|g| g.name == f.name && g.scope == f.scope) {
                return Err(format!(
                    "formula library '{path}': {} is declared twice",
                    f.name
                ));
            }
            all.push(f);
        }
    }
    Ok(all)
}

/// The functions a step of unit `owner` compiles against: every project
/// function (`scope` `None`), plus `owner`'s own, which shadow a project
/// function of the same name; another unit's functions are left out. Borrows
/// the whole list when nothing is unit-local.
pub fn effective<'a>(all: &'a [Function], owner: Option<&str>) -> std::borrow::Cow<'a, [Function]> {
    if all.iter().all(|f| f.scope.is_none()) {
        return std::borrow::Cow::Borrowed(all);
    }
    let mine: std::collections::BTreeSet<&str> = if owner.is_some() {
        (all.iter())
            .filter(|f| f.scope.as_deref() == owner)
            .map(|f| f.name.as_str())
            .collect()
    } else {
        std::collections::BTreeSet::new()
    };
    let kept: Vec<Function> = (all.iter())
        .filter(|f| match f.scope.as_deref() {
            None => !mine.contains(f.name.as_str()),
            Some(scope) => Some(scope) == owner,
        })
        .cloned()
        .collect();
    std::borrow::Cow::Owned(kept)
}

fn function(def: Def, library: &str, version: &str) -> Result<Function, String> {
    let name = def.name.to_ascii_uppercase();
    let valid = name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid || name != def.name {
        return Err(format!("'{}' is no function name (A-Z, 0-9, _)", def.name));
    }
    let (mode, depth) = mode(&name, &def)?;
    let implementation = crate::library_set::body(
        &name,
        def.formula,
        def.rhai,
        def.block,
        (def.set.as_ref(), def.outputs),
    )?;
    let tests = def.tests.list();
    if def.description.trim().is_empty() || (def.examples.is_empty() && tests.is_empty()) {
        return Err(format!(
            "{name} needs a description and at least one example or the saved cases that call it (tests)"
        ));
    }
    let mut f = registry::func(&name, &def.category);
    f.params = params(&name, def.params)?;
    f.returns = ty(&name, &def.returns)?;
    f.blank = def.blank;
    f.description = def.description;
    f.examples = (def.examples.into_iter())
        .map(|e| Example {
            formula: e.formula,
            result: e.result,
        })
        .collect();
    f.tests = tests;
    (f.mode, f.depth) = (mode, depth);
    f.implementation = implementation;
    f.origin = Origin::Library(library.to_owned());
    version.clone_into(&mut f.version);
    Ok(f)
}

/// The mode (`None`: the caller's) and depth limit a function declares;
/// both belong to a formula or a `set` body.
fn mode(name: &str, def: &Def) -> Result<(Option<Mode>, Option<usize>), String> {
    let own = def.numbers.is_some() || def.compare.is_some() || def.divide_by_zero.is_some();
    let computed = def.formula.is_some() || def.set.is_some();
    if (own || def.caller_mode || def.max_expr_depth.is_some()) && !computed {
        return Err(format!(
            "{name}: numbers, compare, divideByZero, callerMode and maxExprDepth belong to a formula or a set"
        ));
    }
    if own && def.caller_mode {
        return Err(format!(
            "{name}: callerMode takes the caller's numbers, compare and divideByZero; give either"
        ));
    }
    if let Some(asked) = def.max_expr_depth
        && !(2..=crate::depth::MOST).contains(&asked)
    {
        return Err(format!(
            "{name}: maxExprDepth {asked}: 2 to {}",
            crate::depth::MOST
        ));
    }
    let numbers = def.numbers.unwrap_or_default();
    let declared = Mode::new(numbers, def.compare.unwrap_or_default(), def.divide_by_zero);
    Ok(((!def.caller_mode).then_some(declared), def.max_expr_depth))
}

fn ty(name: &str, t: &str) -> Result<Ty, String> {
    Ty::parse(t).ok_or_else(|| format!("{name}: unknown type '{t}'"))
}

/// Typed parameters; optional ones (blank when left out) come last.
fn params(name: &str, defs: Vec<ParamDef>) -> Result<Vec<Param>, String> {
    let mut params: Vec<Param> = Vec::new();
    for p in defs {
        let arity = if p.optional {
            Arity::Optional("()".into())
        } else {
            Arity::Required
        };
        if arity == Arity::Required && params.iter().any(|q| q.arity != Arity::Required) {
            return Err(format!("{name}: optional parameters come last"));
        }
        params.push(Param {
            ty: ty(name, &p.ty)?,
            name: p.name,
            arity,
        });
    }
    Ok(params)
}

/// The expression depth an engine needs for the bodies of `library`: the
/// default, or the deepest `maxExprDepth` they declare.
pub fn engine(library: &[Function]) -> usize {
    (library.iter().filter_map(|f| f.depth)).fold(crate::depth::ENGINE, usize::max)
}
