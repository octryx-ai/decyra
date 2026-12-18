//! The names a formula reads that it does not bind itself (`LET`,
//! `LAMBDA`): for the order of a formula set given as a map. And the names
//! a set cannot use, with the reason.

use std::collections::BTreeSet;

use crate::parser::{Expr, Kind};

/// Path roots of `e` outside the names it binds.
pub fn free(e: &Expr) -> BTreeSet<String> {
    free_at(e).into_iter().map(|(name, _)| name).collect()
}

/// Each path root of `e` outside the names it binds, with its column.
pub fn free_at(e: &Expr) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    walk(e, &mut Vec::new(), &mut out);
    out
}

fn walk(e: &Expr, bound: &mut Vec<String>, out: &mut Vec<(String, usize)>) {
    match &e.kind {
        Kind::Path(segments) if !bound.contains(&segments[0]) => {
            out.push((segments[0].clone(), e.col));
        }
        Kind::Neg(x) => walk(x, bound, out),
        Kind::Binary(_, a, b) => {
            walk(a, bound, out);
            walk(b, bound, out);
        }
        Kind::Call(name, args) => call(name, args, bound, out),
        _ => {}
    }
}

/// `LET` binds its names one after the other; `LAMBDA` binds all its
/// parameters for its body.
fn call(name: &str, args: &[Expr], bound: &mut Vec<String>, out: &mut Vec<(String, usize)>) {
    let mark = bound.len();
    let upper = name.to_ascii_uppercase();
    let Some((last, rest)) = args.split_last() else {
        return;
    };
    match upper.as_str() {
        "LET" => {
            for pair in rest.chunks(2) {
                if let [name, value] = pair {
                    walk(value, bound, out);
                    bound.extend(single(name));
                }
            }
        }
        "LAMBDA" => bound.extend(rest.iter().filter_map(single)),
        _ => rest.iter().for_each(|a| walk(a, bound, out)),
    }
    walk(last, bound, out);
    bound.truncate(mark);
}

fn single(e: &Expr) -> Option<String> {
    match &e.kind {
        Kind::Path(segments) if segments.len() == 1 => Some(segments[0].clone()),
        _ => None,
    }
}

/// Why `name` cannot be a name of a set or a parameter; `None` when it can.
pub(crate) fn reserved(name: &str) -> Option<&'static str> {
    Some(match name {
        "event" => "it is the request's input (read as `event.<field>`); choose another name",
        "meta" => "it is the run's metadata (`meta.tenant`, `meta.now`, …); choose another name",
        "nodes" => "it holds the values of earlier steps (`nodes.<step>`); choose another name",
        _ if name.eq_ignore_ascii_case("true") || name.eq_ignore_ascii_case("false") => {
            "it is a boolean value"
        }
        _ if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
            "a name has only letters, digits and `_`"
        }
        _ => return None,
    })
}
