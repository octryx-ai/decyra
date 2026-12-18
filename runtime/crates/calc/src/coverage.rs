//! Library functions whose saved cases are their evidence (`tests:` in place
//! of an inline example): while `decyra test` counts (`start`), each call of
//! such a function is counted; the runner takes the counts after each case
//! (`take`). Outside a test run nothing is counted and nothing is added to the
//! functions.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use rhai::{Engine, ImmutableString};

static ON: AtomicBool = AtomicBool::new(false);
static CALLS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

/// From now on, functions with `tests:` count their calls (set before the
/// bundle is compiled: the counter is part of the compiled function).
pub fn start() {
    ON.store(true, Ordering::SeqCst);
}

pub fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

/// The calls since the last `take`, by function name.
pub fn take() -> BTreeMap<String, u64> {
    std::mem::take(&mut *CALLS.lock().unwrap_or_else(PoisonError::into_inner))
}

fn called(name: &str) {
    let mut calls = CALLS.lock().unwrap_or_else(PoisonError::into_inner);
    *calls.entry(name.to_owned()).or_default() += 1;
}

/// One case pattern or a list of them.
#[derive(serde::Deserialize, Default)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
    #[default]
    None,
}

impl OneOrMany {
    pub fn list(self) -> Vec<String> {
        match self {
            Self::One(p) => vec![p],
            Self::Many(ps) => ps,
            Self::None => Vec::new(),
        }
    }
}

/// The counted call a function's Rhai body starts with while `decyra test`
/// counts (empty otherwise, and for a function without `tests:`).
pub fn prefix(f: &crate::registry::Function) -> String {
    if on() && !f.tests.is_empty() {
        format!("formula_called(\"{}\"); ", f.name)
    } else {
        String::new()
    }
}

pub fn register(engine: &mut Engine) {
    engine.register_fn("formula_called", |name: ImmutableString| called(&name));
}

/// Whether case `case` of suite `suite` is one `pattern` names: `<suite>`
/// (every case of it) or `<suite>/<case>`, `*` standing for any text.
pub fn matches(pattern: &str, suite: &str, case: &str) -> bool {
    match pattern.split_once('/') {
        None => glob(pattern, suite),
        Some((s, c)) => glob(s, suite) && glob(c, case),
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut left) = text.strip_prefix(head) else {
        return false;
    };
    let parts: Vec<&str> = rest.split('*').collect();
    for (i, part) in parts.iter().enumerate() {
        if i == parts.len() - 1 {
            return left.ends_with(part);
        }
        match left.find(part) {
            Some(at) => left = &left[at + part.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns_name_suites_and_cases() {
        assert!(matches("job-checks", "job-checks", "any"));
        assert!(matches(
            "job-checks/rates: *",
            "job-checks",
            "rates: a jump is held"
        ));
        assert!(!matches(
            "job-checks/rates: *",
            "job-checks",
            "tor: shrinks"
        ));
        assert!(matches("*/*held*", "flow", "a jump is held over 10 %"));
        assert!(!matches("flow", "job-checks", "x"));
    }
}
