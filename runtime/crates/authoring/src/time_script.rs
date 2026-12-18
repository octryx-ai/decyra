//! The contribution times a Rhai script writes visibly: `time: <expr>` in a
//! map literal, where the expression is a number, `meta.now`,
//! `meta["now"]` or `now_ms()`. The profile type is the `profile: "<type>"`
//! of the same map, else the only type the script names; a time whose type
//! cannot be told this way is left out.

use crate::producers::Known;
use crate::script_scan::{Tok, expression_end, tokens};
use crate::time_unit::{Found, Time, number};

/// The visible contribution times of script `file` and the modules it
/// imports.
pub(crate) fn times(known: &Known, file: &str) -> Vec<Found> {
    let scan = known.scan(file);
    let only = (!scan.dynamic && scan.named.len() == 1).then(|| scan.named[0].clone());
    let mut out = Vec::new();
    for path in &scan.files {
        let text = std::fs::read_to_string(known.parsed.root.join(path)).unwrap_or_default();
        let toks = tokens(&text);
        for (at, time) in written(&toks) {
            if let Some(profile) = profile_of_map(&toks, at).or_else(|| only.clone()) {
                out.push((profile, time, format!(" (script {path})")));
            }
        }
    }
    out
}

/// Each `time: <expr>` key with a visible time: (index of the key, time).
fn written(toks: &[Tok]) -> Vec<(usize, Time)> {
    let mut out = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        let key = matches!(tok, Tok::Word(w) | Tok::Text(w) if w == "time");
        let dotted = i.checked_sub(1).is_some_and(|b| toks[b].is('.'));
        let colon = toks.get(i + 1).is_some_and(|t| t.is(':'))
            && !toks.get(i + 2).is_some_and(|t| t.is(':'));
        if !key || dotted || !colon {
            continue;
        }
        let end = expression_end(toks, i + 2, &[',', '}']);
        if let Some(time) = of_tokens(&toks[i + 2..end]) {
            out.push((i, time));
        }
    }
    out
}

fn of_tokens(expr: &[Tok]) -> Option<Time> {
    let text: String = (expr.iter())
        .map(|t| match t {
            Tok::Word(w) => w.clone(),
            Tok::Text(t) => format!("\"{t}\""),
            Tok::Punct(c) => c.to_string(),
        })
        .collect();
    match text.as_str() {
        "meta.now" | "meta[\"now\"]" | "now_ms()" => Some(Time::Clock(text)),
        _ => number(&text),
    }
}

/// `profile: "<type>"` among the keys of the map literal around `at`.
fn profile_of_map(toks: &[Tok], at: usize) -> Option<String> {
    let mut depth = 0usize;
    let open = (0..at).rev().find(|&i| match &toks[i] {
        Tok::Punct(')' | ']' | '}') => {
            depth += 1;
            false
        }
        Tok::Punct('(' | '[' | '{') if depth > 0 => {
            depth -= 1;
            false
        }
        Tok::Punct('{') => true,
        _ => false,
    })?;
    let mut start = open + 1;
    loop {
        let key = matches!(toks.get(start), Some(Tok::Word(w) | Tok::Text(w)) if w == "profile");
        if key && toks.get(start + 1).is_some_and(|t| t.is(':')) {
            let closed = toks.get(start + 3).is_some_and(|t| t.is(',') || t.is('}'));
            return match toks.get(start + 2) {
                Some(Tok::Text(name)) if closed => Some(name.clone()),
                _ => None,
            };
        }
        let end = expression_end(toks, start, &[',']);
        if !toks.get(end).is_some_and(|t| t.is(',')) {
            return None;
        }
        start = end + 1;
    }
}
