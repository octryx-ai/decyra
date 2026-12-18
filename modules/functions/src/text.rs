//! Folding for comparisons and regular expressions with a pattern cache.

use std::cell::RefCell;
use std::collections::HashMap;

use decyra_sdk::pattern::Pattern;
use rhai::{Dynamic, Engine};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::{Result, error};

/// Compiled patterns kept per thread; the cache is emptied when full.
const CACHE_SIZE: usize = 256;

thread_local! {
    static PATTERNS: RefCell<HashMap<String, Pattern>> = RefCell::new(HashMap::new());
}

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_fn("fold", fold)
        // True when the text starts with one of the prefixes (a list or
        // table of texts): one call instead of a closure per prefix.
        .register_fn("starts_with_any", |text: &str, prefixes: Dynamic| {
            starts_with_any(text, &prefixes)
        })
        .register_fn("regex_match", |text: &str, pattern: &str| {
            with_regex("regex_match", pattern, |re| re.is_match(text))
        })
        .register_fn("regex_find", |text: &str, pattern: &str| {
            with_regex("regex_find", pattern, |re| {
                (re.find(text)).map(|m| m.map_or(Dynamic::UNIT, Dynamic::from))
            })
        })
        .register_fn("regex_replace", |text: &str, pattern: &str, with: &str| {
            with_regex("regex_replace", pattern, |re| re.replace_all(text, with))
        });
}

fn starts_with_any(text: &str, prefixes: &Dynamic) -> Result<bool> {
    let list = decyra_sdk::as_array(prefixes)
        .ok_or_else(|| error("starts_with_any", "prefixes must be a list of texts"))?;
    for p in &list {
        let p = p
            .read_lock::<rhai::ImmutableString>()
            .ok_or_else(|| error("starts_with_any", "prefixes must be a list of texts"))?;
        if text.starts_with(p.as_str()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn fold(text: &str) -> String {
    text.nfkd()
        .filter(|&c| !is_combining_mark(c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Runs `f` on the compiled `pattern`, compiling it on first use.
fn with_regex<T>(
    name: &str,
    pattern: &str,
    f: impl FnOnce(&Pattern) -> std::result::Result<T, String>,
) -> Result<T> {
    PATTERNS.with_borrow_mut(|patterns| {
        if let Some(re) = patterns.get(pattern) {
            return f(re).map_err(|e| error(name, e).into());
        }
        let re = Pattern::new(pattern).map_err(|e| error(name, format!("invalid pattern: {e}")))?;
        let result = f(&re).map_err(|e| error(name, e))?;
        if patterns.len() >= CACHE_SIZE {
            patterns.clear();
        }
        patterns.insert(pattern.to_owned(), re);
        Ok(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached() -> usize {
        PATTERNS.with_borrow(HashMap::len)
    }

    #[test]
    fn a_pattern_is_compiled_once_and_the_cache_stays_bounded() {
        for _ in 0..3 {
            assert!(with_regex("t", "^a+$", |re| re.is_match("aaa")).unwrap());
            assert!(with_regex("t", r"(?<!\\)x", |re| re.is_match(r"\\x ax")).unwrap());
        }
        assert_eq!(cached(), 2);
        assert!(with_regex("t", "(", |_| Ok(())).is_err());
        assert_eq!(cached(), 2, "invalid patterns are not kept");
        for i in 0..=CACHE_SIZE {
            with_regex("t", &format!("x{i}"), |_| Ok(())).unwrap();
        }
        assert!(cached() <= CACHE_SIZE);
    }
}
