//! Cell and row helpers of the formula and script matrix functions: count
//! by wildcard pattern, add to a cell, replace-or-append and insert at a
//! position.

use rhai::{Dynamic, FLOAT};

use super::Matrix;
use crate::loose;

impl Matrix {
    /// Number of rows whose cell text matches a wildcard pattern (`*` any
    /// characters, `?` one character).
    pub fn count_pattern(&self, col: usize, pattern: &str, case_insensitive: bool) -> usize {
        let pat: Vec<char> = if case_insensitive {
            pattern.to_lowercase().chars().collect()
        } else {
            pattern.chars().collect()
        };
        self.rows
            .iter()
            .filter(|r| {
                let text = loose::text(&r[col]);
                let chars: Vec<char> = if case_insensitive {
                    text.to_lowercase().chars().collect()
                } else {
                    text.chars().collect()
                };
                glob_match(&pat, &chars)
            })
            .count()
    }

    /// Adds `delta` to a numeric cell inside the rows; leaves missing or empty cells unchanged.
    pub fn add_cell(&mut self, col: usize, rec: &Dynamic, delta: FLOAT) {
        let Some(i) = self.index(rec) else {
            return;
        };
        let cell = &self.rows[i][col];
        if cell.is_unit() || loose::text(cell).is_empty() {
            return;
        }
        let sum = Dynamic::from_float(loose::num(cell) + delta);
        let stored = self.spec.0.columns[col].store(&sum);
        self.rows_mut()[i][col] = stored;
    }

    /// Replaces row `rec` (1..=len) or appends when `rec == len + 1`.
    pub fn set_record_or_append(&mut self, rec: &Dynamic, values: &[Dynamic]) {
        let n = loose::num(rec).trunc();
        #[allow(clippy::cast_precision_loss)]
        let len = self.rows.len() as FLOAT;
        if n >= 1.0 && n <= len {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let i = n as usize - 1;
            let row = self.spec.row(values);
            self.rows_mut()[i] = row;
        } else if (n - (len + 1.0)).abs() < FLOAT::EPSILON {
            self.push(values);
        }
    }

    /// Inserts a row at 1-based position `rec` (1..=len + 1), truncating to `max_rows`.
    pub fn insert_at(&mut self, rec: &Dynamic, values: &[Dynamic]) {
        let n = loose::num(rec).trunc();
        #[allow(clippy::cast_precision_loss)]
        let limit = (self.rows.len() + 1) as FLOAT;
        if !(n >= 1.0 && n <= limit) {
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let at = n as usize - 1;
        let row = self.spec.row(values);
        let max = self.spec.0.max_rows;
        let rows = self.rows_mut();
        rows.insert(at, row);
        if max > 0 && rows.len() > max {
            rows.truncate(max);
        }
    }
}

/// Iterative glob matcher: `*` matches any sequence of characters, `?` matches any single character.
fn glob_match(pat: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    let (mut star, mut backtrack) = (None, 0);
    while t < text.len() {
        if p < pat.len() && (pat[p] == '?' || pat[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '*' {
            star = Some(p);
            p += 1;
            backtrack = t;
        } else if let Some(s) = star {
            p = s + 1;
            backtrack += 1;
            t = backtrack;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}
