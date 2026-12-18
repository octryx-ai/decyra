//! `decyra fmt [--check]`: the formulas of a solution in the project form
//! laid out as people read them. A formula longer than `LONG` characters
//! (on one line) is a `|-` block, its calls over lines within the width
//! (`decyra_calc::pretty`, only whitespace outside texts changes);
//! shorter formulas and everything else stay as written. Files of shared
//! folders (`shared:`) are the project's too and laid out alike. Formatting
//! twice changes nothing. `--check` lists what it would change and fails then,
//! for CI.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};

/// From this length on (on one line) a formula is a block.
const LONG: usize = 250;
/// The width of a block's lines, its indentation included.
const WIDTH: usize = 118;

/// The files of the solution at `root` whose formulas `fmt` lays out
/// differently, with how many formulas each; written unless `check`.
pub fn run(root: &Path, check: bool) -> Result<BTreeMap<String, usize>> {
    let texts = decyra_authoring::formula_texts(root)
        .map_err(|diagnostics| decyra_model::LoadError { diagnostics })?;
    let mut by_file: BTreeMap<String, Vec<decyra_authoring::FormulaText>> = BTreeMap::new();
    for t in texts {
        if decyra_calc::one_line(&t.text).chars().count() > LONG {
            by_file.entry(t.file.clone()).or_default().push(t);
        }
    }
    let mut changed = BTreeMap::new();
    for (file, mut texts) in by_file {
        let path = root.join(&file);
        let old = std::fs::read_to_string(&path).with_context(|| format!("read {file}"))?;
        let mut lines: Vec<String> = old.split('\n').map(str::to_owned).collect();
        texts.sort_by_key(|t| std::cmp::Reverse(t.line));
        let mut n = 0;
        for t in &texts {
            if let Some((at, end, new)) = block(&lines, t)
                && lines[at..end] != new[..]
            {
                lines.splice(at..end, new);
                n += 1;
            }
        }
        if n > 0 {
            if !check {
                std::fs::write(&path, lines.join("\n")).with_context(|| format!("write {file}"))?;
            }
            changed.insert(file, n);
        }
    }
    Ok(changed)
}

/// A one-line value with a comment after it (` #` outside quotes): left as
/// it is, so the comment stays.
fn commented(value: &str) -> bool {
    let (mut quote, mut prev) = (None, ' ');
    for c in value.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && prev.is_whitespace() => return true,
            _ => {}
        }
        prev = c;
    }
    false
}

/// The `:` after the key that starts at `from` (plain or quoted).
fn colon_after(chars: &[char], from: usize) -> Option<usize> {
    let mut i = from;
    if let Some(q @ ('"' | '\'')) = chars.get(from).copied() {
        i = from + 1 + chars[from + 1..].iter().position(|c| *c == q)? + 1;
    }
    let at = i + chars[i..].iter().position(|c| *c == ':')?;
    matches!(chars.get(at + 1), None | Some(' ')).then_some(at)
}

/// The lines `at..end` that hold the formula `t` and the block that should
/// stand there; `None` for a formula in a flow mapping or one that does not
/// lay out.
fn block(
    lines: &[String],
    t: &decyra_authoring::FormulaText,
) -> Option<(usize, usize, Vec<String>)> {
    let at = t.line.checked_sub(1)?;
    let line = lines.get(at)?;
    let chars: Vec<char> = line.chars().collect();
    let key = t.column.checked_sub(1)?;
    let colon = colon_after(&chars, key)?;
    let head: String = chars[..=colon].iter().collect::<String>() + " ";
    let value: String = chars[colon + 1..].iter().collect();
    if head.contains('{') || head.contains('[') || commented(&value) {
        return None;
    }
    let indent = key + 2;
    let body = decyra_calc::pretty(&t.text, WIDTH.checked_sub(indent)?)?;
    let mut new = vec![format!("{}|-", head)];
    new.extend(body.iter().map(|l| format!("{}{l}", " ".repeat(indent))));
    // The value's lines: indented more than the key; blank lines only between them.
    let (mut end, mut last) = (at + 1, at + 1);
    while end < lines.len() {
        let l = &lines[end];
        if !l.trim().is_empty() {
            if l.len() - l.trim_start().len() <= key {
                break;
            }
            last = end + 1;
        }
        end += 1;
    }
    Some((at, last, new))
}
