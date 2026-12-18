//! A library function written as a formula set: `set:` (the list form of
//! a set: entries, `if`/`then`/`else`, `loop`, `scope`) over the
//! parameters, `outputs:` the names it gives. With one output the function
//! gives that value; with several a record of them (blank ones left out).
//! The body is untyped (a function has no step's types) and reads no file
//! and no block. A parameter the body assigns keeps its argument until then.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::{self, SetDef};
use crate::mode::Mode;
use crate::registry::{Function, Impl};
use crate::set::{self, Set};
use crate::translate::{Translator, string};
use crate::typed::Types;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    set: SetDef,
    outputs: Vec<String>,
}

/// The implementation of a function with `set` and `outputs`, checked.
pub fn implementation(
    name: &str,
    set: &Value,
    outputs: Option<Vec<String>>,
) -> Result<Impl, String> {
    let outputs = outputs
        .filter(|o| !o.is_empty())
        .ok_or_else(|| format!("{name}: a `set` body names its `outputs`"))?;
    let text = json!({"set": set, "outputs": outputs}).to_string();
    let _: Body = serde_json::from_str(&text).map_err(|e| format!("{name}: set: {e}"))?;
    Ok(Impl::Set(text))
}

/// The Rhai body of function `f` (its parameters are `v_<name>`) and the
/// engine depth it needs. A body that declares no depth and nests deeper
/// than a function body may by default (a loop inside a loop) is given the
/// highest depth; nothing to set in a project file.
pub fn rhai(
    f: &Function,
    text: &str,
    library: &[Function],
    caller: Mode,
) -> Result<(String, usize), String> {
    let own = crate::library::engine(std::slice::from_ref(f));
    match translate(f, text, library, caller, own) {
        Err(e) if f.depth.is_none() && e.contains("too complex") => {
            let most = crate::depth::MOST;
            translate(f, text, library, caller, most).map(|body| (body, most))
        }
        other => other.map(|body| (body, own)),
    }
}

fn translate(
    f: &Function,
    text: &str,
    library: &[Function],
    caller: Mode,
    engine: usize,
) -> Result<String, String> {
    let at = |e: String| format!("library function {}: {e}", f.name);
    let body: Body = serde_json::from_str(text).map_err(|e| at(e.to_string()))?;
    let mut cx = Translator::new(f.mode.unwrap_or(caller), library);
    cx.pure = true;
    cx.limit = crate::depth::in_function(engine);
    for p in &f.params {
        cx.bind(&p.name, 1).map_err(|e| at(e.to_string()))?;
    }
    let no_file = |path: &str| Err(format!("a function's set reads no file ('{path}')"));
    let x = config::entries(&body.set, &no_file, config::Blocks::Unknown).map_err(at)?;
    let types = Types::default();
    let set = Set {
        entries: x.entries,
        ordered: x.ordered,
        outputs: Some(body.outputs.clone()),
        types: &types,
        hidden: &x.hidden,
        origins: &x.origins,
        keep_blank: false,
    };
    let mut block = set::compile(&set, &mut cx).map_err(at)?;
    // A parameter the body assigns is a name of the set: it starts with its
    // argument (the set declares every name blank, which would hide it).
    for p in &f.params {
        let blank = format!("let v_{} = (); ", p.name);
        block = block.replacen(&blank, &format!("let v_{0} = v_{0}; ", p.name), 1);
    }
    Ok(match body.outputs.as_slice() {
        [one] => format!("formula_get({block}, {}, ())", string(one)),
        _ => block,
    })
}

/// The one implementation a function names.
pub(crate) fn body(
    name: &str,
    formula: Option<String>,
    rhai: Option<String>,
    block: Option<String>,
    (set, outputs): (Option<&Value>, Option<Vec<String>>),
) -> Result<Impl, String> {
    match (formula, rhai, block, set) {
        (Some(f), None, None, None) => Ok(Impl::Formula(f)),
        (None, Some(r), None, None) => Ok(Impl::Rhai(r)),
        (None, None, Some(b), None) => Ok(Impl::Block(b)),
        (None, None, None, Some(set)) => implementation(name, set, outputs),
        _ => Err(format!(
            "{name} needs exactly one of formula, rhai, block, set"
        )),
    }
}
