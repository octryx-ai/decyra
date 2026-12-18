//! Where the value after `profile:` in a script comes from: the text
//! literals and the fields of steps (tables) that flow into it. A light
//! follow of names within one file — `for kind in …`, `let kind = …`,
//! `kind = …` and guards `<list>.contains(kind)` — with a table alias
//! (`let tb = nodes.tables;`) known by its name in every file of the
//! script. Whatever it cannot follow (a function parameter, a call, an
//! index) makes the flow unsure.

use std::collections::{BTreeMap, BTreeSet};

use crate::script_scan::{Tok, expression_end};

/// How deep names are followed.
const DEPTH: usize = 4;

/// What the run-time types of a script may be.
#[derive(Default, Clone)]
pub(crate) struct Flow {
    /// Text literals that flow into `profile:`.
    pub texts: BTreeSet<String>,
    /// Fields of steps that flow into it: (step, field path).
    pub tables: BTreeSet<(String, String)>,
    /// Some value could not be followed.
    pub unsure: bool,
}

impl Flow {
    fn unsure() -> Self {
        Self {
            unsure: true,
            ..Self::default()
        }
    }

    pub fn add(&mut self, other: Flow) {
        self.texts.extend(other.texts);
        self.tables.extend(other.tables);
        self.unsure |= other.unsure;
    }
}

/// Table alias name → step name.
pub(crate) type Aliases = BTreeMap<String, String>;

/// The flow into every `profile: <expr>` of the file with tokens `toks`
/// that is not a text literal; `None` when it has none.
pub(crate) fn of_sites(toks: &[Tok], aliases: &Aliases) -> Option<Flow> {
    let mut flow = None::<Flow>;
    for i in 0..toks.len() {
        let key = match &toks[i] {
            Tok::Word(w) | Tok::Text(w) => w == "profile",
            Tok::Punct(_) => false,
        };
        let after_dot = i > 0 && toks[i - 1].is('.');
        let colon = toks.get(i + 1).is_some_and(|t| t.is(':'))
            && !toks.get(i + 2).is_some_and(|t| t.is(':'));
        if !key || after_dot || !colon {
            continue;
        }
        let end = expression_end(toks, i + 2, &[',', '}']);
        if let [Tok::Text(_)] = &toks[i + 2..end] {
            continue;
        }
        let found = eval(&toks[i + 2..end], toks, aliases, 0);
        flow.get_or_insert_default().add(found);
    }
    flow
}

/// Every field of a step the file reads: `nodes.<step>.<field>` and
/// `<alias>.<field>`.
pub(crate) fn table_reads(toks: &[Tok], aliases: &Aliases, out: &mut BTreeSet<(String, String)>) {
    for start in 0..toks.len() {
        if start > 0 && toks[start - 1].is('.') {
            continue;
        }
        let segs = chain_at(toks, start);
        match segs.as_slice() {
            [nodes, step, field, ..] if nodes == "nodes" => {
                out.insert((step.clone(), field.clone()));
            }
            [alias, field, ..] if aliases.contains_key(alias) => {
                out.insert((aliases[alias].clone(), field.clone()));
            }
            _ => {}
        }
    }
}

/// What the expression `expr` (tokens of `toks`) may be.
fn eval(expr: &[Tok], toks: &[Tok], aliases: &Aliases, depth: usize) -> Flow {
    match expr {
        [Tok::Text(text)] => Flow {
            texts: BTreeSet::from([text.clone()]),
            ..Flow::default()
        },
        [open, inner @ .., close] if open.is('[') && close.is(']') => {
            let mut flow = Flow::default();
            for tok in inner {
                match tok {
                    Tok::Text(text) => {
                        flow.texts.insert(text.clone());
                    }
                    Tok::Punct(',' | '[' | ']') => {}
                    _ => return Flow::unsure(),
                }
            }
            flow
        }
        _ => {
            let segs = chain_at(expr, 0);
            let whole = !segs.is_empty()
                && expr.iter().filter(|t| !t.is('?')).count() == segs.len() * 2 - 1;
            match segs.as_slice() {
                _ if segs.is_empty() || !whole => Flow::unsure(),
                [nodes, step, rest @ ..] if nodes == "nodes" && !rest.is_empty() => {
                    table(step, rest)
                }
                [alias, rest @ ..] if aliases.contains_key(alias) && !rest.is_empty() => {
                    table(&aliases[alias], rest)
                }
                [name] if depth < DEPTH => origins(name, toks, aliases, depth + 1),
                _ => Flow::unsure(),
            }
        }
    }
}

fn table(step: &str, rest: &[String]) -> Flow {
    Flow {
        tables: BTreeSet::from([(step.to_owned(), rest.join("."))]),
        ..Flow::default()
    }
}

/// What the name `var` may be: its loops, assignments and parameters; a
/// value it cannot follow counts as its guards (`<list>.contains(var)`)
/// when it has any.
fn origins(var: &str, toks: &[Tok], aliases: &Aliases, depth: usize) -> Flow {
    let (mut found, mut guards) = (Vec::new(), Vec::new());
    let is_var = |i: usize| toks.get(i).and_then(Tok::word) == Some(var);
    for i in 0..toks.len() {
        let after_dot = i > 0 && toks[i - 1].is('.');
        match toks[i].word() {
            Some("for") => {
                if let Some((from, end)) = looped(toks, i, &is_var) {
                    found.push(eval(&toks[from..end], toks, aliases, depth));
                }
            }
            Some("fn") => {
                let end = expression_end(toks, i + 3, &[')']);
                if (i + 3..end).any(is_var) {
                    found.push(Flow::unsure());
                }
            }
            Some("contains") if after_dot && toks.get(i + 1).is_some_and(|t| t.is('(')) => {
                if is_var(i + 2) && toks.get(i + 3).is_some_and(|t| t.is(')')) {
                    let start = chain_start(toks, i - 1);
                    guards.push(eval(&toks[start..i - 1], toks, aliases, depth));
                }
            }
            Some(w) if w == var && !after_dot => {
                let assigns = toks.get(i + 1).is_some_and(|t| t.is('='))
                    && !toks.get(i + 2).is_some_and(|t| t.is('='));
                if assigns {
                    let end = expression_end(toks, i + 2, &[';']);
                    found.push(eval(&toks[i + 2..end], toks, aliases, depth));
                } else if grows(toks, i) {
                    found.push(Flow::unsure());
                }
            }
            _ => {}
        }
    }
    resolve(found, guards)
}

/// For the loop `for` at `i` over the name: where the list it runs over
/// lies.
fn looped(toks: &[Tok], i: usize, is_var: &dyn Fn(usize) -> bool) -> Option<(usize, usize)> {
    let at = if toks.get(i + 1).is_some_and(|t| t.is('(')) {
        i + 2
    } else {
        i + 1
    };
    let k = (at..toks.len().min(at + 8)).find(|&k| toks[k].word() == Some("in"))?;
    (at..k)
        .any(is_var)
        .then(|| (k + 1, expression_end(toks, k + 1, &['{'])))
}

/// The origins of a name; one that cannot be followed is replaced by the
/// guards when they are all known.
fn resolve(found: Vec<Flow>, guards: Vec<Flow>) -> Flow {
    if found.is_empty() {
        return Flow::unsure();
    }
    let guard = (!guards.is_empty() && guards.iter().all(|g| !g.unsure)).then(|| {
        let mut all = Flow::default();
        for g in guards {
            all.add(g);
        }
        all
    });
    let mut flow = Flow::default();
    for origin in found {
        match (&guard, origin.unsure) {
            (Some(guard), true) => flow.add(guard.clone()),
            _ => flow.add(origin),
        }
    }
    flow
}

/// The names of the chain `a.b?.c` starting at `start`.
fn chain_at(toks: &[Tok], start: usize) -> Vec<String> {
    let mut segs = Vec::new();
    let mut i = start;
    while let Some(word) = toks.get(i).and_then(Tok::word) {
        segs.push(word.to_owned());
        if toks.get(i + 1).is_some_and(|t| t.is('?')) {
            i += 1;
        }
        if !toks.get(i + 1).is_some_and(|t| t.is('.')) {
            break;
        }
        i += 2;
    }
    segs
}

/// Where the chain ending before the `.` at `dot` starts.
fn chain_start(toks: &[Tok], dot: usize) -> usize {
    let mut start = dot;
    while start > 0 {
        let (prev, at) = (&toks[start - 1], &toks[start]);
        let joint = |t: &Tok| t.is('.') || t.is('?');
        let link = (prev.is('?') && at.is('.')) || (joint(prev) && at.word().is_some());
        if (prev.word().is_some() && joint(at)) || link {
            start -= 1;
        } else {
            break;
        }
    }
    start
}

/// The name at `i` grows: `x.push(…)`, `x.append(…)`, `x.insert(…)`,
/// `x += …`.
fn grows(toks: &[Tok], i: usize) -> bool {
    let method = toks.get(i + 1).is_some_and(|t| t.is('.'))
        && matches!(
            toks.get(i + 2).and_then(Tok::word),
            Some("push" | "append" | "insert")
        );
    let added =
        toks.get(i + 1).is_some_and(|t| t.is('+')) && toks.get(i + 2).is_some_and(|t| t.is('='));
    method || added
}
