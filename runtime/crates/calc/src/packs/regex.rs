//! `REGEX_MATCH`, `REGEX_EXTRACT`, `REGEX_REPLACE`: Rust `regex` syntax, and
//! look-around and back-references (`decyra_values::pattern`); compiled
//! patterns cached per thread.

use std::cell::RefCell;
use std::collections::HashMap;

use decyra_values::pattern::Pattern;
use rhai::{Dynamic, Engine};

use super::{Res, count, text_of, whole};

/// Compiled patterns kept per thread.
const REGEX_CACHE: usize = 256;

thread_local! {
    static PATTERNS: RefCell<HashMap<String, Pattern>> = RefCell::new(HashMap::new());
}

fn with_regex<T>(
    pattern: &str,
    what: &str,
    f: impl FnOnce(&Pattern) -> Result<T, String>,
) -> Res<T> {
    PATTERNS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if !cache.contains_key(pattern) {
            let re = Pattern::new(pattern)
                .map_err(|e| format!("formula: {what}: invalid pattern: {e}"))?;
            if cache.len() >= REGEX_CACHE {
                cache.clear();
            }
            cache.insert(pattern.to_owned(), re);
        }
        f(&cache[pattern]).map_err(|e| format!("formula: {what}: {e}").into())
    })
}

fn regex_match(s: Dynamic, pattern: Dynamic) -> Res<bool> {
    let s = text_of(&s, "REGEX_MATCH")?;
    with_regex(&text_of(&pattern, "REGEX_MATCH")?, "REGEX_MATCH", |re| {
        re.is_match(&s)
    })
}

fn regex_extract(s: Dynamic, pattern: Dynamic, group: Dynamic) -> Res<Dynamic> {
    let s = text_of(&s, "REGEX_EXTRACT")?;
    let group = count(whole(&group, "REGEX_EXTRACT")?);
    with_regex(
        &text_of(&pattern, "REGEX_EXTRACT")?,
        "REGEX_EXTRACT",
        |re| (re.group(&s, group)).map(|hit| hit.map_or(Dynamic::UNIT, Dynamic::from)),
    )
}

fn regex_replace(s: Dynamic, pattern: Dynamic, by: Dynamic) -> Res<String> {
    let (s, by) = (
        text_of(&s, "REGEX_REPLACE")?,
        text_of(&by, "REGEX_REPLACE")?,
    );
    with_regex(
        &text_of(&pattern, "REGEX_REPLACE")?,
        "REGEX_REPLACE",
        |re| re.replace_all(&s, by.as_str()),
    )
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_regex_match", regex_match)
        .register_fn("formula_regex_extract", regex_extract)
        .register_fn("formula_regex_replace", regex_replace);
}
