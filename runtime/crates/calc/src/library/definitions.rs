//! The Rhai functions of the library a step's translation calls, each
//! translated in the step's mode.

use std::collections::{BTreeMap, BTreeSet};

use super::engine;
use crate::functions::library_fn;
use crate::mode::Mode;
use crate::registry::{Function, Impl};
use crate::translate::Translator;

/// The Rhai functions of the library the translation calls, and those
/// they call in turn, in the mode of the step `caller` where a function
/// takes it; with the engine depth they need (`depth::ENGINE` without any).
pub fn definitions(
    library: &[Function],
    used: &BTreeSet<String>,
    caller: Mode,
) -> Result<(String, usize), String> {
    let mut defined: BTreeMap<usize, String> = BTreeMap::new();
    let mut depth = crate::depth::ENGINE;
    let mut todo: Vec<usize> = (library.iter().enumerate())
        .filter(|(_, f)| used.contains(&f.name))
        .map(|(i, _)| i)
        .collect();
    while let Some(i) = todo.pop() {
        if defined.contains_key(&i) {
            continue;
        }
        let Some((code, needs)) = definition(&library[i], library, caller)? else {
            continue;
        };
        depth = depth.max(needs);
        let calls = |g: &Function| code.contains(&format!("{}(", library_fn(&g.name)));
        todo.extend(
            (library.iter().enumerate())
                .filter(|(_, g)| calls(g))
                .map(|(j, _)| j),
        );
        defined.insert(i, code);
    }
    Ok((defined.into_values().collect(), depth))
}

/// The Rhai function of `f` and the engine depth it needs; none for a
/// function that is no Rhai function (a block).
fn definition(
    f: &Function,
    library: &[Function],
    caller: Mode,
) -> Result<Option<(String, usize)>, String> {
    let params: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
    let vars: Vec<String> = params.iter().map(|p| format!("v_{p}")).collect();
    let own = engine(std::slice::from_ref(f));
    let (args, body, needs) = match &f.implementation {
        Impl::Rhai(body) => (params.join(", "), body.clone(), own),
        Impl::Formula(formula) => (
            vars.join(", "),
            formula_body(f, formula, library, caller)?,
            own,
        ),
        Impl::Set(text) => {
            let (body, needs) = crate::library_set::rhai(f, text, library, caller)?;
            (vars.join(", "), body, needs)
        }
        _ => return Ok(None),
    };
    let count = crate::coverage::prefix(f);
    let code = format!("fn {}({args}) {{ {count}{body} }}\n", library_fn(&f.name));
    Ok(Some((code, needs)))
}

/// The Rhai of a formula body over the parameters `v_<name>`.
fn formula_body(
    f: &Function,
    formula: &str,
    library: &[Function],
    caller: Mode,
) -> Result<String, String> {
    let mut cx = Translator::new(f.mode.unwrap_or(caller), library);
    cx.pure = true;
    cx.limit = crate::depth::in_function(engine(std::slice::from_ref(f)));
    for p in &f.params {
        cx.bind(&p.name, 1)
            .map_err(|e| format!("{}: {e}", f.name))?;
    }
    let expr = crate::parser::parse(formula).and_then(|e| cx.expr(&e));
    Ok(expr
        .map_err(|e| format!("library function {}: {e}", f.name))?
        .rhai)
}
