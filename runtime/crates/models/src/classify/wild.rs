//! The wildcard entries of a classifier. Prefix (`a*`) and suffix (`*a`)
//! patterns sit in hash maps by their literal, looked up once per distinct
//! literal length; other patterns are tried in table order. A lookup
//! gives the earliest matching entry.

use rustc_hash::FxHashMap;

use super::glob::Pattern;

#[derive(Default, Debug)]
pub struct Wild {
    /// Per `[case-sensitive, ignoring case]`.
    prefixes: [Literals; 2],
    suffixes: [Literals; 2],
    /// `(entry, ignore case, pattern)` in table order.
    others: Vec<(u32, bool, Pattern)>,
}

/// Literals with the earliest entry each, and their distinct lengths.
#[derive(Default, Debug)]
struct Literals {
    entries: FxHashMap<Box<str>, u32>,
    lengths: Vec<usize>,
}

impl Literals {
    fn add(&mut self, literal: Box<str>, entry: u32) {
        if !self.lengths.contains(&literal.len()) {
            self.lengths.push(literal.len());
            self.lengths.sort_unstable();
        }
        self.entries.entry(literal).or_insert(entry);
    }

    /// The earliest entry whose literal is a prefix (or a suffix) of `text`.
    fn find(&self, text: &str, prefix: bool) -> Option<u32> {
        let mut best: Option<u32> = None;
        for &n in self.lengths.iter().take_while(|&&n| n <= text.len()) {
            let at = if prefix { n } else { text.len() - n };
            if !text.is_char_boundary(at) {
                continue;
            }
            let part = if prefix { &text[..n] } else { &text[at..] };
            if let Some(&e) = self.entries.get(part) {
                best = Some(best.map_or(e, |b| b.min(e)));
            }
        }
        best
    }
}

impl Wild {
    pub fn add(&mut self, pattern: Pattern, entry: u32, ignore_case: bool) {
        let side = usize::from(ignore_case);
        match pattern {
            Pattern::Prefix(p) => self.prefixes[side].add(p, entry),
            Pattern::Suffix(s) => self.suffixes[side].add(s, entry),
            other => self.others.push((entry, ignore_case, other)),
        }
    }

    /// The earliest matching entry before `before`.
    pub fn find(&self, text: &str, lower: &str, before: Option<u32>) -> Option<u32> {
        let limit = before.unwrap_or(u32::MAX);
        let mut best: Option<u32> = None;
        for (side, input) in [(0, text), (1, lower)] {
            for found in [
                self.prefixes[side].find(input, true),
                self.suffixes[side].find(input, false),
            ] {
                best = match (best, found) {
                    (Some(b), Some(f)) => Some(b.min(f)),
                    (b, f) => b.or(f),
                };
            }
        }
        let limit = best.map_or(limit, |b| b.min(limit));
        let other = (self.others.iter())
            .take_while(|(e, _, _)| *e < limit)
            .find(|(_, ci, p)| p.matches(if *ci { lower } else { text }))
            .map(|(e, _, _)| *e);
        other.or(best).filter(|&e| e < before.unwrap_or(u32::MAX))
    }
}
