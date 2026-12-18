//! The shape of a `REDUCE` over a record state: a `RECORD` literal with
//! distinct text names in, the same names out at the end of the lambda's
//! `LET` chain.

use std::collections::BTreeSet;

use super::lambda;
use crate::parser::{Expr, Kind};

/// Whether `e` gives a record built in the formula: a `RECORD` literal, or
/// a `REDUCE` whose state is one in and out (also when it falls back).
pub fn builds_record(e: &Expr) -> bool {
    if record(e).is_some() {
        return true;
    }
    let Kind::Call(f, args) = &e.kind else {
        return false;
    };
    if !f.eq_ignore_ascii_case("REDUCE") || !(3..=4).contains(&args.len()) {
        return false;
    }
    let initial = pairs(&args[0]);
    let next = (lambda(&args[2], 2, "REDUCE").ok())
        .and_then(|(_, body)| tail(body))
        .and_then(pairs);
    matches!((initial, next), (Some(a), Some(b)) if names_of(&a) == names_of(&b))
}

pub(super) fn names_of<'e>(pairs: &[(&'e str, &Expr)]) -> BTreeSet<&'e str> {
    pairs.iter().map(|(n, _)| *n).collect()
}

/// The names and values of a `RECORD` literal with distinct text names.
pub(super) fn pairs(e: &Expr) -> Option<Vec<(&str, &Expr)>> {
    let args = record(e)?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for pair in args.chunks(2) {
        let (Kind::Text(name), [_, value]) = (&pair[0].kind, pair) else {
            return None;
        };
        seen.insert(name.as_str()).then_some(())?;
        out.push((name.as_str(), value));
    }
    Some(out)
}

pub(super) fn record(e: &Expr) -> Option<&[Expr]> {
    match &e.kind {
        Kind::Call(f, args) if f.eq_ignore_ascii_case("RECORD") && args.len() % 2 == 0 => {
            Some(args)
        }
        _ => None,
    }
}

/// The arguments of a well-formed `LET`.
pub(super) fn let_args(e: &Expr) -> Option<&[Expr]> {
    match &e.kind {
        Kind::Call(f, args) if f.eq_ignore_ascii_case("LET") && args.len() % 2 == 1 => {
            (args.len() >= 3).then_some(args.as_slice())
        }
        _ => None,
    }
}

/// The expression a `LET` chain ends in (the body itself without one).
pub(super) fn tail(e: &Expr) -> Option<&Expr> {
    match let_args(e) {
        Some(args) => tail(&args[args.len() - 1]),
        None => Some(e),
    }
}
