//! Step names in expressions: `country.found` reads the value of step
//! `country`, which the engine keeps as `nodes.country`; or step names
//! renamed (`rename_expression`, `rename_template`). The rewrite skips
//! strings, comments, property names (`x.country`), function names
//! (`country(…)`), map keys (`#{country: 1}`) and module paths (`a::b`).

use std::collections::BTreeSet;

/// An expression with step names made `nodes.<name>`, and the names used.
pub fn expression(source: &str, known: &dyn Fn(&str) -> bool) -> (String, BTreeSet<String>) {
    let mut rewriter = Rewriter::new(source, known);
    rewriter.code(false);
    (rewriter.out, rewriter.used)
}

/// A template value: only the `${…}` parts are expressions; `\${` stays.
pub fn template(text: &str, known: &dyn Fn(&str) -> bool) -> (String, BTreeSet<String>) {
    let mut rewriter = Rewriter::new(text, known);
    rewriter.template();
    (rewriter.out, rewriter.used)
}

/// An expression with each step name that `rename` gives a new name for
/// replaced (also after `nodes.`), and the old names replaced.
pub fn rename_expression(source: &str, rename: &Rename<'_>) -> (String, BTreeSet<String>) {
    let mut rewriter = Rewriter::new(source, &|_| false);
    rewriter.rename = Some(rename);
    rewriter.code(false);
    (rewriter.out, rewriter.used)
}

/// As `rename_expression` for the `${…}` parts of a template value.
pub fn rename_template(text: &str, rename: &Rename<'_>) -> (String, BTreeSet<String>) {
    let mut rewriter = Rewriter::new(text, &|_| false);
    rewriter.rename = Some(rename);
    rewriter.template();
    (rewriter.out, rewriter.used)
}

impl Rewriter<'_> {
    /// The text, its `${…}` parts as code.
    fn template(&mut self) {
        while let Some(c) = self.peek(0) {
            if c == '\\' && self.peek(1) == Some('$') {
                self.copy(2);
            } else if c == '$' && self.peek(1) == Some('{') && self.placeholder() {
                // `${setting:…}` / `${secret:…}`: filled in when the bundle loads, no expression.
                self.copy_through('}');
            } else if c == '$' && self.peek(1) == Some('{') {
                self.copy(2);
                self.code(true);
            } else {
                self.copy(1);
            }
        }
    }
}

/// The new name of a step, if it has one.
pub type Rename<'a> = dyn Fn(&str) -> Option<String> + 'a;

struct Rewriter<'a> {
    chars: Vec<char>,
    at: usize,
    out: String,
    used: BTreeSet<String>,
    known: &'a dyn Fn(&str) -> bool,
    /// Renaming instead of `nodes.`: the new name of a step, if any.
    rename: Option<&'a Rename<'a>>,
}

impl<'a> Rewriter<'a> {
    fn new(source: &str, known: &'a dyn Fn(&str) -> bool) -> Self {
        Self {
            chars: source.chars().collect(),
            at: 0,
            out: String::with_capacity(source.len() + 16),
            used: BTreeSet::new(),
            known,
            rename: None,
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).copied()
    }

    /// At `${setting:` or `${secret:`.
    fn placeholder(&self) -> bool {
        let rest: String = self.chars[self.at..].iter().take(10).collect();
        rest.starts_with("${setting:") || rest.starts_with("${secret:")
    }

    /// Copies up to and including `end` (or to the end of the text).
    fn copy_through(&mut self, end: char) {
        while let Some(c) = self.peek(0) {
            self.copy(1);
            if c == end {
                break;
            }
        }
    }

    fn copy(&mut self, count: usize) {
        for _ in 0..count {
            if let Some(c) = self.peek(0) {
                self.out.push(c);
                self.at += 1;
            }
        }
    }

    /// Code up to the end, or (`braced`) up to and including its closing `}`.
    fn code(&mut self, braced: bool) {
        let mut depth = 0_usize;
        while let Some(c) = self.peek(0) {
            match c {
                '"' | '\'' => self.quoted(c),
                '`' => self.backtick(),
                '/' if matches!(self.peek(1), Some('/' | '*')) => self.comment(),
                '{' => {
                    depth += 1;
                    self.copy(1);
                }
                '}' if braced && depth == 0 => {
                    self.copy(1);
                    return;
                }
                '}' => {
                    depth = depth.saturating_sub(1);
                    self.copy(1);
                }
                c if c.is_ascii_alphabetic() || c == '_' => self.identifier(),
                c if c.is_ascii_digit() => self.number(),
                _ => self.copy(1),
            }
        }
    }

    fn quoted(&mut self, quote: char) {
        self.copy(1);
        while let Some(c) = self.peek(0) {
            self.copy(if c == '\\' { 2 } else { 1 });
            if c == quote {
                return;
            }
        }
    }

    /// A backtick string: text, with `${…}` parts as code.
    fn backtick(&mut self) {
        self.copy(1);
        while let Some(c) = self.peek(0) {
            if c == '`' {
                self.copy(1);
                return;
            }
            if c == '$' && self.peek(1) == Some('{') {
                self.copy(2);
                self.code(true);
            } else {
                self.copy(if c == '\\' { 2 } else { 1 });
            }
        }
    }

    fn comment(&mut self) {
        let block = self.peek(1) == Some('*');
        self.copy(2);
        while let Some(c) = self.peek(0) {
            if block && c == '*' && self.peek(1) == Some('/') {
                self.copy(2);
                return;
            }
            if !block && c == '\n' {
                return;
            }
            self.copy(1);
        }
    }

    /// Digits and what follows them (`1e3`, `0x1f`, `1_000`) stay as they are.
    fn number(&mut self) {
        while self
            .peek(0)
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            if self.peek(0) == Some('.') && !self.peek(1).is_some_and(|c| c.is_ascii_digit()) {
                return;
            }
            self.copy(1);
        }
    }

    fn identifier(&mut self) {
        let start = self.at;
        while self
            .peek(0)
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            self.at += 1;
        }
        let name: String = self.chars[start..self.at].iter().collect();
        let before: Vec<char> = (self.chars[..start].iter().rev())
            .filter(|c| !c.is_whitespace())
            .take(2)
            .copied()
            .collect();
        let after_at = (self.at..self.chars.len()).find(|&i| !self.chars[i].is_whitespace());
        let after = after_at.map(|i| self.chars[i]);
        let module =
            after == Some(':') && after_at.and_then(|i| self.chars.get(i + 1)) == Some(&':');
        let key = after == Some(':') && !module;
        let property = matches!(before.as_slice(), ['.', ..] | [':', ':']);
        if let Some(rename) = self.rename {
            let step = !property || self.after_nodes(start);
            let new = (step && !key && !module && after != Some('(')).then(|| rename(&name));
            if let Some(new) = new.flatten() {
                self.out.push_str(&new);
                self.used.insert(name);
                return;
            }
            self.out.push_str(&name);
            return;
        }
        if !property && !key && !module && after != Some('(') && (self.known)(&name) {
            self.out.push_str("nodes.");
            self.used.insert(name.clone());
        }
        self.out.push_str(&name);
    }

    /// True when the word at `start` follows `nodes.` (`nodes.country`).
    fn after_nodes(&self, start: usize) -> bool {
        let before: String = self.chars[..start].iter().collect();
        let Some(head) = before.trim_end().strip_suffix('.') else {
            return false;
        };
        let head = head.trim_end();
        head.ends_with("nodes")
            && !head[..head.len() - 5]
                .ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    }
}
