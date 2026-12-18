//! The context a formula set reads (`event`, `meta`, `nodes.<id>`, its
//! types), each bound once to a local at the top of the set. Rhai finds a
//! local declared in the script by its position, but a variable of the
//! caller's scope by name, searching back over every local of the set:
//! with thousands of names each read cost as much as the names before it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::lexer::Error;
use crate::translate::{BLOCK, Code, Translator};

/// The local that holds `root` in a set; any other root as it is.
pub fn local(cx: &mut Translator<'_>, root: String) -> String {
    let Some(roots) = cx.roots.as_mut() else {
        return root;
    };
    if !(root == "event" || root == "meta" || root.starts_with("nodes.")) {
        return root;
    }
    let local = format!("r_{}", root.replace('.', "_"));
    roots.insert(local.clone(), root);
    local
}

/// `let r_event = event; …` for the roots read. A table is shared, not
/// copied; a node stays `nodes.<id>` so the engine checks the dependency.
pub fn prelude(roots: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (local, root) in roots {
        let _ = write!(out, "let {local} = {root}; ");
    }
    out
}

/// A single formula with the roots it reads bound first: its `LET` and lambda
/// names are locals, too. A root read once outside a loop is read in place, so
/// a node passed to a function is copied once, not into a local first.
pub fn wrap(
    code: &Code,
    roots: &BTreeMap<String, String>,
    cx: &Translator<'_>,
) -> Result<String, Error> {
    let mut rhai = code.rhai.clone();
    let mut bound = BTreeMap::new();
    // in a loop (a lambda) a root read once in the body is read per item
    let looped = ["for", "while", "loop"]
        .iter()
        .any(|k| occurrences(&rhai, k) > 0);
    for (local, root) in roots {
        match occurrences(&rhai, local) {
            1 if !looped => rhai = replace_token(&rhai, local, root),
            _ => _ = bound.insert(local.clone(), root.clone()),
        }
    }
    if bound.is_empty() {
        return Ok(rhai);
    }
    cx.check(code.depth + BLOCK, code.col)?;
    Ok(format!("{{ {}{rhai} }}", prelude(&bound)))
}

/// Where `name` stands as a whole identifier in `rhai`, outside string and
/// character literals.
fn positions(rhai: &str, name: &str) -> Vec<usize> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let (mut quote, mut escaped) = (None, false);
    for (at, c) in rhai.char_indices() {
        if let Some(q) = quote {
            match c {
                '\\' if !escaped => escaped = true,
                c if c == q && !escaped => quote = None,
                _ => escaped = false,
            }
            continue;
        }
        if matches!(c, '"' | '`' | '\'') {
            quote = Some(c);
        } else if rhai[at..].starts_with(name)
            && !rhai[..at].ends_with(word)
            && !rhai[at + name.len()..].starts_with(word)
        {
            out.push(at);
        }
    }
    out
}

fn occurrences(rhai: &str, name: &str) -> usize {
    positions(rhai, name).len()
}

fn replace_token(rhai: &str, name: &str, with: &str) -> String {
    let mut out = rhai.to_owned();
    for at in positions(rhai, name).into_iter().rev() {
        out.replace_range(at..at + name.len(), with);
    }
    out
}
