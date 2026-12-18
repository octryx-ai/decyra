//! Inclusive numeric ranges compiled into disjoint pieces: the distinct
//! bounds sorted, and per piece (each bound itself, and the open gap after
//! it) the earliest entry whose range covers it. A lookup is one binary
//! search; overlaps are resolved once at load.

pub use super::config::Overlap;

/// No entry covers the piece.
const NONE: u32 = u32::MAX;

/// A range of entry `entry`.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub lo: f64,
    pub hi: f64,
    pub entry: u32,
}

#[derive(Default, Debug)]
pub struct Ranges {
    bounds: Vec<f64>,
    /// `2 · bounds.len() - 1` pieces: bound 0, gap 0, bound 1, …
    pieces: Vec<u32>,
}

/// `a-b` with two decimal numbers (an optional leading `-` each), blanks
/// around them allowed.
pub fn parse(text: &str) -> Option<(f64, f64)> {
    let text = text.trim();
    let start = usize::from(text.starts_with('-'));
    let split = start + text[start..].find('-')?;
    let number = |s: &str| {
        let s = s.trim();
        let digits = s.strip_prefix('-').unwrap_or(s);
        let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
        let decimal = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
        (decimal(int) && decimal(frac))
            .then(|| s.parse::<f64>().ok())
            .flatten()
    };
    Some((number(&text[..split])?, number(&text[split + 1..])?))
}

impl Ranges {
    /// The pieces of `ranges`; with `Overlap::Error`, ranges of different
    /// entries that share a point fail.
    pub fn new(mut ranges: Vec<Range>, overlap: Overlap) -> Result<Self, String> {
        for r in &mut ranges {
            if !(r.lo.is_finite() && r.hi.is_finite()) || r.lo > r.hi {
                return Err(format!(
                    "entry {}: range {}-{} is empty",
                    r.entry, r.lo, r.hi
                ));
            }
            // -0 and 0 are one bound.
            r.lo += 0.0;
            r.hi += 0.0;
        }
        if overlap == Overlap::Error {
            check_overlaps(&mut ranges)?;
        }
        let mut bounds: Vec<f64> = ranges.iter().flat_map(|r| [r.lo, r.hi]).collect();
        bounds.sort_by(f64::total_cmp);
        bounds.dedup();
        let mut pieces = vec![NONE; (2 * bounds.len()).saturating_sub(1)];
        // Earliest entry first: a piece keeps the first entry that paints it;
        // `next` skips painted pieces so each is painted once.
        ranges.sort_by_key(|r| r.entry);
        let mut next: Vec<usize> = (0..=pieces.len()).collect();
        for r in &ranges {
            let at = |x: f64| 2 * bounds.partition_point(|b| *b < x);
            let (from, to) = (at(r.lo), at(r.hi));
            let mut i = find(&mut next, from);
            while i <= to {
                pieces[i] = r.entry;
                next[i] = i + 1;
                i = find(&mut next, i + 1);
            }
        }
        Ok(Self { bounds, pieces })
    }

    /// The entry whose range covers `x` (the earliest where they overlap).
    pub fn find(&self, x: f64) -> Option<u32> {
        if x.is_nan() || self.bounds.is_empty() {
            return None;
        }
        let x = x + 0.0;
        let piece = match self.bounds.binary_search_by(|b| b.total_cmp(&x)) {
            Ok(i) => 2 * i,
            Err(i) if i > 0 && i < self.bounds.len() => 2 * i - 1,
            Err(_) => return None,
        };
        Some(self.pieces[piece]).filter(|&e| e != NONE)
    }
}

/// The first unpainted piece at or after `i` (path halving).
fn find(next: &mut [usize], mut i: usize) -> usize {
    while next[i] != i {
        next[i] = next[next[i]];
        i = next[i];
    }
    i
}

fn check_overlaps(ranges: &mut [Range]) -> Result<(), String> {
    ranges.sort_by(|a, b| a.lo.total_cmp(&b.lo).then(a.entry.cmp(&b.entry)));
    let mut widest: Option<Range> = None;
    for r in ranges.iter() {
        if let Some(w) = widest.filter(|w| r.lo <= w.hi && w.entry != r.entry) {
            return Err(format!(
                "entries {} and {}: ranges {}-{} and {}-{} overlap",
                w.entry, r.entry, w.lo, w.hi, r.lo, r.hi
            ));
        }
        if widest.is_none_or(|w| r.hi > w.hi) {
            widest = Some(*r);
        }
    }
    Ok(())
}
