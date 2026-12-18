//! Literals of the translation: numbers and text.

use std::fmt::Write as _;

use crate::lexer::Error;

/// An integer literal, or a float literal (also for integers too large).
pub(super) fn number(text: &str, col: usize) -> Result<String, Error> {
    if let Ok(int) = text.parse::<i64>() {
        return Ok(int.to_string());
    }
    match text.parse::<f64>() {
        Ok(float) if float.is_finite() => {
            let float = float.to_string();
            Ok(if float.contains('.') {
                float
            } else {
                float + ".0"
            })
        }
        _ => Err(Error::new(col, "the number is too large")),
    }
}

/// A Rhai string literal. `$` and `.` are escaped as well, so text never
/// reads as a template (`${`) or as a node reference (`nodes.x`).
pub fn string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '$' | '.' => {
                let _ = write!(out, "\\x{:02X}", u32::from(c));
            }
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
