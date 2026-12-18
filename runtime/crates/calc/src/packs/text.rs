//! `LEFT`, `RIGHT`, `MID`, `TRIM`, `POSITION`, `CONTAINS`, `STARTS_WITH`, `ENDS_WITH`,
//! `REMOVE_PREFIX_ONCE`, `SUFFIX_FROM`, `SUBSTITUTE`, `COUNT_OCCURRENCES`, `SPLIT`,
//! `TEXTJOIN`. Positions and lengths
//! count characters, not bytes.

use rhai::{Array, Dynamic, Engine, INT, ImmutableString};

use super::{Res, count, int, list, text_of, whole};
use crate::numbers::Num;
use crate::runtime::{fail, kind};

fn left(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn right(s: &str, n: usize) -> String {
    let len = s.chars().count();
    s.chars().skip(len.saturating_sub(n)).collect()
}

fn mid(s: &str, start: INT, n: usize) -> String {
    let skip = count(start.max(1) - 1);
    s.chars().skip(skip).take(n).collect()
}

/// 1-based character position of `part` from character `start`, 0 if absent.
fn position(s: &str, part: &str, start: INT) -> INT {
    let skip = count(start.max(1) - 1);
    let from = if skip == s.chars().count() {
        s.len()
    } else {
        match s.char_indices().nth(skip) {
            Some((b, _)) => b,
            None => return 0,
        }
    };
    s[from..]
        .find(part)
        .map_or(0, |b| int(s[..from + b].chars().count() + 1))
}

fn occurrences(s: &str, part: &str) -> INT {
    if part.is_empty() {
        0
    } else {
        int(s.matches(part).count())
    }
}

/// The text `&` makes of a value (numbers in decimal, booleans TRUE/FALSE).
fn joined(x: &Dynamic, what: &str) -> Res<String> {
    if let Some(s) = x.read_lock::<ImmutableString>() {
        return Ok(s.to_string());
    }
    if let Ok(b) = x.as_bool() {
        return Ok(if b { "TRUE" } else { "FALSE" }.into());
    }
    match Num::get(x) {
        Some(Num::Int(i)) => Ok(i.to_string()),
        Some(Num::Float(f)) => Ok(f.to_string()),
        None => fail(&format!(
            "{what} joins text, numbers and booleans, got {}",
            kind(x)
        )),
    }
}

fn left_of(s: Dynamic, n: Dynamic) -> Res<String> {
    Ok(left(&text_of(&s, "LEFT")?, count(whole(&n, "LEFT")?)))
}

fn right_of(s: Dynamic, n: Dynamic) -> Res<String> {
    Ok(right(&text_of(&s, "RIGHT")?, count(whole(&n, "RIGHT")?)))
}

fn mid_of(s: Dynamic, start: Dynamic, n: Dynamic) -> Res<String> {
    let start = whole(&start, "MID")?;
    Ok(mid(&text_of(&s, "MID")?, start, count(whole(&n, "MID")?)))
}

fn trim_of(s: Dynamic) -> Res<String> {
    Ok(text_of(&s, "TRIM")?.trim().to_owned())
}

fn position_of(s: Dynamic, part: Dynamic, start: Dynamic) -> Res<INT> {
    let (s, part) = (text_of(&s, "POSITION")?, text_of(&part, "POSITION")?);
    Ok(position(&s, &part, whole(&start, "POSITION")?))
}

/// The text without `prefix` at its start, once; otherwise unchanged.
fn remove_prefix_once(s: Dynamic, prefix: Dynamic) -> Res<String> {
    let s = text_of(&s, "REMOVE_PREFIX_ONCE")?;
    let prefix = text_of(&prefix, "REMOVE_PREFIX_ONCE")?;
    Ok(s.strip_prefix(prefix.as_str()).unwrap_or(&s).to_owned())
}

/// The text from the first `marker` on (the marker included); otherwise unchanged.
fn suffix_from(s: Dynamic, marker: Dynamic) -> Res<String> {
    let (s, marker) = (
        text_of(&s, "SUFFIX_FROM")?,
        text_of(&marker, "SUFFIX_FROM")?,
    );
    Ok(s.find(marker.as_str())
        .map_or_else(|| s.to_string(), |at| s[at..].to_owned()))
}

fn index_of_any(s: Dynamic, chars: Dynamic) -> Res<INT> {
    let (s, chars) = (
        text_of(&s, "INDEX_OF_ANY")?,
        text_of(&chars, "INDEX_OF_ANY")?,
    );
    Ok(s.chars()
        .enumerate()
        .find(|(_, ch)| chars.contains(*ch))
        .map_or(0, |(i, _)| int(i + 1)))
}

/// `CONTAINS`, `STARTS_WITH`, `ENDS_WITH`.
// Incoming lists can be lazy tables as well as native arrays.
fn member(x: Dynamic, xs: Dynamic, flags: INT) -> Res<bool> {
    if xs.is_string() {
        test_text(&xs, &x, "CONTAINS", |a, b| a.contains(b))
    } else {
        crate::runtime::contains(&x, &crate::values::items(xs)?, flags)
    }
}

fn test_text(s: &Dynamic, part: &Dynamic, what: &str, test: fn(&str, &str) -> bool) -> Res<bool> {
    Ok(test(&text_of(s, what)?, &text_of(part, what)?))
}

fn substitute(s: Dynamic, old: Dynamic, new: Dynamic) -> Res<String> {
    let (s, old) = (text_of(&s, "SUBSTITUTE")?, text_of(&old, "SUBSTITUTE")?);
    let new = text_of(&new, "SUBSTITUTE")?;
    Ok(if old.is_empty() {
        s.to_string()
    } else {
        s.replace(old.as_str(), &new)
    })
}

fn count_occurrences(s: Dynamic, part: Dynamic) -> Res<INT> {
    let what = "COUNT_OCCURRENCES";
    Ok(occurrences(&text_of(&s, what)?, &text_of(&part, what)?))
}

fn split(s: Dynamic, sep: Dynamic) -> Res<Array> {
    let (s, sep) = (text_of(&s, "SPLIT")?, text_of(&sep, "SPLIT")?);
    if sep.is_empty() {
        return fail("SPLIT needs a separator that is not empty");
    }
    Ok(s.split(sep.as_str())
        .map(|p| Dynamic::from(p.to_owned()))
        .collect())
}

fn textjoin(sep: Dynamic, items: Dynamic) -> Res<String> {
    let sep = text_of(&sep, "TEXTJOIN")?;
    let parts: Res<Vec<String>> = list(&items, "TEXTJOIN")?
        .iter()
        .map(|x| joined(x, "TEXTJOIN"))
        .collect();
    Ok(parts?.join(&sep))
}

pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_left", left_of)
        .register_fn("formula_right", right_of)
        .register_fn("formula_mid", mid_of)
        .register_fn("formula_trim", trim_of)
        .register_fn("formula_position", position_of)
        .register_fn("formula_index_of_any", index_of_any)
        .register_fn("formula_member", |x: Dynamic, xs: Dynamic| member(x, xs, 0))
        .register_fn("formula_member", member)
        .register_fn("formula_contains", |s: Dynamic, part: Dynamic| {
            test_text(&s, &part, "CONTAINS", |a, b| a.contains(b))
        })
        .register_fn("formula_starts_with", |s: Dynamic, part: Dynamic| {
            test_text(&s, &part, "STARTS_WITH", |a, b| a.starts_with(b))
        })
        .register_fn("formula_ends_with", |s: Dynamic, part: Dynamic| {
            test_text(&s, &part, "ENDS_WITH", |a, b| a.ends_with(b))
        })
        .register_fn("formula_remove_prefix_once", remove_prefix_once)
        .register_fn("formula_suffix_from", suffix_from)
        .register_fn("formula_substitute", substitute)
        .register_fn("formula_count_occurrences", count_occurrences)
        .register_fn("formula_split", split)
        .register_fn("formula_textjoin", textjoin);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_characters() {
        assert_eq!(position("grüezi grüezi", "zi", 1), 5);
        assert_eq!(position("grüezi grüezi", "zi", 6), 12);
        assert_eq!(position("abc", "x", 1), 0);
        assert_eq!(position("abc", "", 4), 4);
        assert_eq!(mid("grüezi", 3, 2), "üe");
        assert_eq!(
            index_of_any(Dynamic::from("grüezi"), Dynamic::from("zü")).unwrap(),
            3
        );
        assert_eq!(
            index_of_any(Dynamic::from("abc"), Dynamic::from("xyz")).unwrap(),
            0
        );
    }
}
