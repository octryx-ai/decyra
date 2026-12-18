//! A light scan of a Rhai script for profile types: no parser, only tokens
//! — words, text literals and punctuation, comments skipped. It finds text
//! literals, `profile: …` in map literals, `import "<module>"`, the table
//! aliases (`let tb = nodes.tables;`) and the fields of steps the script
//! reads (`nodes.tables.kinds`, `tb.kinds`).

use crate::producers::Scan;

/// One token of a script.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Tok {
    /// A name, keyword or number.
    Word(String),
    /// A text literal.
    Text(String),
    /// Any other character.
    Punct(char),
}

impl Tok {
    pub fn is(&self, c: char) -> bool {
        *self == Tok::Punct(c)
    }

    pub fn word(&self) -> Option<&str> {
        match self {
            Tok::Word(w) => Some(w),
            _ => None,
        }
    }
}

/// The tokens of `text`.
pub(crate) fn tokens(text: &str) -> Vec<Tok> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            i = skip_until(&chars, i, "\n");
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i = skip_until(&chars, i + 2, "*/") + 2;
        } else if c == '"' {
            let (literal, end) = string(&chars, i);
            out.push(Tok::Text(literal));
            i = end;
        } else if c == '`' {
            i = skip_until(&chars, i + 1, "`") + 1;
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Word(chars[start..i].iter().collect()));
        } else {
            if !c.is_whitespace() {
                out.push(Tok::Punct(c));
            }
            i += 1;
        }
    }
    out
}

/// Adds what the script `file` with tokens `toks` says to `scan`; returns
/// the modules it imports.
pub(crate) fn scan(toks: &[Tok], scan: &mut Scan) -> Vec<String> {
    let mut imports = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        let before = i.checked_sub(1).map(|b| &toks[b]);
        match tok {
            Tok::Text(literal) => {
                if before.and_then(Tok::word) == Some("import") {
                    imports.push(literal.clone());
                } else if literal == "profile" {
                    key(toks, i + 1, scan);
                }
                scan.texts.insert(literal.clone());
            }
            Tok::Word(w) if w == "profile" && !before.is_some_and(|b| b.is('.')) => {
                key(toks, i + 1, scan);
            }
            Tok::Word(w) if w == "let" => alias(toks, i + 1, scan),
            _ => {}
        }
    }
    imports
}

/// After `profile`: `: "<type>"` names a type, `: <expr>` chooses one at
/// run time.
fn key(toks: &[Tok], at: usize, scan: &mut Scan) {
    if !toks.get(at).is_some_and(|t| t.is(':')) || toks.get(at + 1).is_some_and(|t| t.is(':')) {
        return;
    }
    let end = expression_end(toks, at + 1, &[',', '}']);
    match &toks[at + 1..end] {
        [Tok::Text(literal)] => {
            if !scan.named.contains(literal) {
                scan.named.push(literal.clone());
            }
        }
        _ => scan.dynamic = true,
    }
}

/// `let <name> = nodes.<step>;` makes `<name>` an alias of the step.
fn alias(toks: &[Tok], at: usize, scan: &mut Scan) {
    if let [
        Tok::Word(name),
        eq,
        Tok::Word(nodes),
        dot,
        Tok::Word(step),
        end,
        ..,
    ] = &toks[at..]
        && eq.is('=')
        && nodes == "nodes"
        && dot.is('.')
        && (end.is(';') || end.is('}'))
    {
        scan.aliases.insert(name.clone(), step.clone());
    }
}

/// The index of the first of `stops` at depth 0 from `from`, else the end.
pub(crate) fn expression_end(toks: &[Tok], from: usize, stops: &[char]) -> usize {
    let mut depth = 0usize;
    for (i, tok) in toks.iter().enumerate().skip(from) {
        if let Tok::Punct(c) = tok {
            if depth == 0 && stops.contains(c) {
                return i;
            }
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => return i,
                ')' | ']' | '}' => depth -= 1,
                _ => {}
            }
        }
    }
    toks.len()
}

/// The text literal starting at `start` (a `"`) and the index after it.
fn string(chars: &[char], start: usize) -> (String, usize) {
    let mut out = String::new();
    let mut i = start + 1;
    while i < chars.len() && chars[i] != '"' {
        if chars[i] == '\\' {
            i += 1;
        }
        if let Some(c) = chars.get(i) {
            out.push(*c);
        }
        i += 1;
    }
    (out, i + 1)
}

/// The index where `end` starts at or after `from`, else the end.
fn skip_until(chars: &[char], from: usize, end: &str) -> usize {
    let end: Vec<char> = end.chars().collect();
    let mut i = from;
    while i < chars.len() && !chars[i..].starts_with(&end) {
        i += 1;
    }
    i
}
