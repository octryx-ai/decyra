use super::{
    Entry, Parsed,
    infer::{self, Seen},
    order,
};
use crate::parser::Expr;
use std::collections::{BTreeMap, BTreeSet};

use std::fmt::Write as _;

use crate::lexer::Error;
use crate::parser::{self, Kind};
use crate::registry::Ty;
use crate::translate::{IF, Translator};
use crate::typed::Types;

pub struct Set<'a> {
    pub entries: Vec<Entry>,
    /// List form: in order. Map form: ordered by what each entry reads.
    pub ordered: bool,
    pub outputs: Option<Vec<String>>,
    pub types: &'a Types,
    /// Group conditions and scope locals: no outputs.
    pub hidden: &'a BTreeSet<String>,
    /// The written entry each entry comes from (`config::Expanded`).
    pub origins: &'a [usize],
    /// A blank output stays in the record (null) instead of left out.
    pub keep_blank: bool,
}

/// The number messages give entry `index`: its written entry.
fn number(origins: &[usize], index: usize) -> usize {
    origins.get(index).copied().unwrap_or(index + 1)
}

/// The entries parsed, in the order they run.
fn parse(set: &Set<'_>) -> Result<Vec<Parsed>, String> {
    let mut parsed = Vec::new();
    for (i, entry) in set.entries.iter().enumerate() {
        let (name, text) = match entry {
            Entry::Assign { name, formula } => (Some(name.clone()), formula),
            Entry::StopIf(text) => (None, text),
        };
        let expr = parser::parse(text)
            .map_err(|e| context(name.as_deref(), number(set.origins, i), &e))?;
        parsed.push((name, expr));
    }
    if set.ordered {
        Ok(parsed)
    } else {
        order(parsed)
    }
}

pub fn compile(set: &Set<'_>, cx: &mut Translator<'_>) -> Result<String, String> {
    let parsed = parse(set)?;
    let vars = variables(&parsed, set.types);
    let known: BTreeSet<&String> = vars.iter().collect();
    let outputs = (set.outputs.clone()).unwrap_or_else(|| {
        (vars.iter())
            .filter(|v| !set.hidden.contains(*v))
            .cloned()
            .collect()
    });
    if let Some(local) = outputs.iter().find(|o| set.hidden.contains(*o)) {
        return Err(format!(
            "formula set: output '{local}' is a scope's local name or a group's condition"
        ));
    }
    if let Some(unknown) = outputs.iter().find(|o| !known.contains(o)) {
        return Err(format!(
            "formula set: output '{unknown}' is never assigned nor typed"
        ));
    }
    let mut body = String::new();
    for var in &vars {
        cx.bind(var, 1)
            .map_err(|e| format!("formula set, '{var}': {e}"))?;
        let (ty, float) = set.types.kind(var);
        cx.declare(var, ty, float);
        let _ = write!(body, "let v_{var} = {}; ", set.types.initial(var));
    }
    records_only(&parsed, set.types).for_each(|name| cx.hold_map(name));
    cx.roots = Some(BTreeMap::new());
    cx.types = Some(set.types.clone());
    body.push_str(&typed_entries(cx, set.types, (&parsed, set.origins))?);
    body.push_str(&crate::values::set_record(&outputs, set.keep_blank));
    let roots = crate::roots::prelude(&cx.roots.take().unwrap_or_default());
    Ok(format!("{{ {}{roots}{body}", set.types.prelude()))
}

/// The entries, translated a second time when untyped names turn out to
/// have a static type (`infer.rs`). Should the second translation fail
/// (a type check the first did not see), the first stands.
fn typed_entries(
    cx: &mut Translator<'_>,
    types: &Types,
    (parsed, origins): (&[Parsed], &[usize]),
) -> Result<String, String> {
    let mut seen = Seen::new();
    let first = entries(cx, types, (parsed, origins), &mut seen)?;
    let inferred = infer::types(parsed, types, &seen);
    if inferred.is_empty() {
        return Ok(first);
    }
    for (name, ty, float) in &inferred {
        cx.declare(name, *ty, *float);
    }
    let second = entries(cx, types, (parsed, origins), &mut Seen::new());
    if second.is_err() {
        for (name, ..) in &inferred {
            cx.declare(name, Ty::Any, false);
        }
    }
    Ok(second.unwrap_or(first))
}

/// The statements of the entries, in a `loop` when one is `stopIf`.
fn entries(
    cx: &mut Translator<'_>,
    types: &Types,
    (parsed, origins): (&[Parsed], &[usize]),
    seen: &mut Seen,
) -> Result<String, String> {
    let stops = parsed.iter().any(|(name, _)| name.is_none());
    let mut body = String::from(if stops { "loop { " } else { "" });
    for (i, (name, expr)) in parsed.iter().enumerate() {
        let stmt = match name {
            Some(name) => statement(cx, types, name, expr, seen).map(|(s, _)| s),
            None => stop(cx, expr),
        };
        body.push_str(&stmt.map_err(|e| context(name.as_deref(), number(origins, i), &e))?);
        body.push(' ');
    }
    if stops {
        body.push_str("break; } ");
    }
    Ok(body)
}

/// The error of written entry `at` (from 1, in the order the entries run;
/// for an ordered set that is the written order, where a name may repeat).
fn context(name: Option<&str>, at: usize, e: &Error) -> String {
    match name {
        Some(name) => format!("formula set, '{name}' (entry {at}): {e}"),
        None => format!("formula set, stopIf (entry {at}): {e}"),
    }
}

/// Assigned names in the order of their first assignment, then the typed
/// names nothing assigns.
fn variables(parsed: &[Parsed], types: &Types) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let assigned = parsed.iter().filter_map(|(n, _)| n.as_ref());
    (assigned.chain(types.names()))
        .filter(|name| seen.insert(name.as_str()))
        .cloned()
        .collect()
}

/// Untyped names every entry of which assigns a record the set builds:
/// they hold such a record or blank.
fn records_only<'p>(parsed: &'p [Parsed], types: &Types) -> impl Iterator<Item = &'p str> {
    let mut out = BTreeSet::new();
    let mut not = BTreeSet::new();
    for (name, e) in parsed {
        let Some(name) = name.as_deref() else {
            continue;
        };
        if !types.has(name) && crate::lambda::builds_record(e) {
            out.insert(name);
        } else {
            not.insert(name);
        }
    }
    out.into_iter().filter(move |n| !not.contains(n))
}

fn keeps(e: &Expr, name: &str) -> bool {
    matches!(&e.kind, Kind::Path(s) if s.len() == 1 && s[0] == name)
}

/// The statement of `name: e` and its depth. `IF(c, a, name)` (also with
/// the name as `then`, also nested) assigns only in the branch that
/// changes it; `m: INSERT_RECORD(m, …)` on a matrix variable changes it in
/// place; anything else assigns the value stored in the name's type.
fn statement(
    cx: &mut Translator<'_>,
    types: &Types,
    name: &str,
    e: &Expr,
    seen: &mut Seen,
) -> Result<(String, usize), Error> {
    if keeps(e, name) {
        return Ok((String::new(), 0));
    }
    if let Kind::Call(f, args) = &e.kind {
        if f.eq_ignore_ascii_case("IF") && args.len() == 3 {
            let test = cx.expr(&args[0])?;
            let test = cx.guard(&test, "IF")?;
            let (yes, a) = statement(cx, types, name, &args[1], seen)?;
            let (no, b) = statement(cx, types, name, &args[2], seen)?;
            let depth = test.depth.max(a).max(b) + IF;
            cx.check(depth, e.col)?;
            let stmt = if no.is_empty() {
                format!("if {} {{ {yes} }}", test.rhai)
            } else {
                format!("if {} {{ {yes} }} else {{ {no} }}", test.rhai)
            };
            return Ok((stmt, depth));
        }
        if let Some(stmt) = in_place(cx, types, name, e, f, args)? {
            return Ok(stmt);
        }
    }
    let code = cx.expr(e)?;
    infer::note(seen, name, code.ty, code.float);
    let stmt = format!("v_{name} = {};", types.store(name, &code.rhai, code.float));
    Ok((stmt, code.depth + 1))
}

fn in_place(
    cx: &mut Translator<'_>,
    types: &Types,
    name: &str,
    e: &Expr,
    f: &str,
    args: &[Expr],
) -> Result<Option<(String, usize)>, Error> {
    let method = cx.function(f).and_then(|f| f.in_place);
    let (Some(method), true) = (method, types.is_matrix(name)) else {
        return Ok(None);
    };
    if !args.first().is_some_and(|a| keeps(a, name)) {
        return Ok(None);
    }
    // The whole call once for its checks (arity, types).
    cx.expr(e)?;
    let rest = args[1..]
        .iter()
        .map(|a| cx.expr(a))
        .collect::<Result<Vec<_>, _>>()?;
    let list: Vec<&str> = rest.iter().map(|c| c.rhai.as_str()).collect();
    let depth = rest.iter().map(|c| c.depth).max().unwrap_or(0) + 2;
    Ok(Some((
        format!("v_{name}.{method}({});", list.join(", ")),
        depth,
    )))
}

fn stop(cx: &mut Translator<'_>, e: &Expr) -> Result<String, Error> {
    let test = cx.expr(e)?;
    let test = cx.guard(&test, "stopIf")?;
    Ok(format!("if {} {{ break; }}", test.rhai))
}
