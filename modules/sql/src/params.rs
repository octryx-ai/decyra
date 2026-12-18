//! Named parameters of a query: `$account` becomes `$1`, so a value is bound
//! and never becomes SQL text. The scan follows PostgreSQL's own lexer: what
//! stands in a string, a quoted identifier, a comment or a dollar-quoted
//! string is text and stays as it is.

#[cfg(test)]
mod tests;

use std::error::Error;
use std::fmt::Write as _;

use bytes::BytesMut;
use serde_json::Value;
use tokio_postgres::types::{Format, IsNull, ToSql, Type};

/// The query as the server takes it, and the parameter names in the order of
/// their numbers. A name used twice has one number.
#[derive(Debug)]
pub(crate) struct Bound {
    pub sql: String,
    pub names: Vec<String>,
}

/// Replaces every named parameter by its number.
pub(crate) fn bind(sql: &str) -> Result<Bound, String> {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut names: Vec<String> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let end = match bytes[at] {
            b'\'' => string_end(sql, at),
            b'"' => identifier_end(sql, at),
            b'-' if bytes.get(at + 1) == Some(&b'-') => line_end(sql, at),
            b'/' if bytes.get(at + 1) == Some(&b'*') => block_end(sql, at),
            b'$' if !continues_identifier(sql, at) => {
                let (end, name) = dollar(sql, at)?;
                if let Some(name) = name {
                    let number = if let Some(index) = names.iter().position(|known| *known == name)
                    {
                        index + 1
                    } else {
                        names.push(name);
                        names.len()
                    };
                    let _ = write!(out, "${number}");
                    at = end;
                    continue;
                }
                end
            }
            _ => plain_end(sql, at),
        };
        out.push_str(&sql[at..end]);
        at = end;
    }
    Ok(Bound { sql: out, names })
}

/// What a `$` starts: a dollar-quoted string, a named parameter or neither.
fn dollar(sql: &str, at: usize) -> Result<(usize, Option<String>), String> {
    let bytes = sql.as_bytes();
    let name = at + 1;
    if bytes.get(name).is_some_and(u8::is_ascii_digit) {
        return Err("query: positional parameters ($1) are not supported; \
                    name the parameter, e.g. $account"
            .to_owned());
    }
    let mut end = name;
    while bytes.get(end).is_some_and(|byte| is_tag(*byte)) {
        end += 1;
    }
    if bytes.get(end) == Some(&b'$') {
        // A dollar-quoted string runs to the next `$tag$`, or to the end.
        let tag = &sql[at..=end];
        let close = sql[end + 1..]
            .find(tag)
            .map_or(bytes.len(), |found| end + 1 + found + tag.len());
        return Ok((close, None));
    }
    let parameter = &sql[name..end];
    let named = parameter
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && parameter
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_');
    Ok((end, named.then(|| parameter.to_owned())))
}

/// A tag character of a dollar-quoted string: letters, digits, `_` and
/// everything outside ASCII.
fn is_tag(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// True when the `$` at `at` belongs to an identifier (`a$b`, `a$$b`), not
/// to a parameter or a dollar-quoted string.
fn continues_identifier(sql: &str, at: usize) -> bool {
    at > 0 && (is_tag(sql.as_bytes()[at - 1]) || sql.as_bytes()[at - 1] == b'$')
}

/// The end of the plain text at `at`: up to the next quote, comment or `$`.
fn plain_end(sql: &str, at: usize) -> usize {
    let bytes = sql.as_bytes();
    let mut end = at;
    while end < bytes.len() && !matches!(bytes[end], b'\'' | b'"' | b'-' | b'/' | b'$') {
        end += 1;
    }
    end.max(at + 1)
}

/// The end of the string literal at `at`; `''` is a quote inside it, and in
/// an `E'…'` or `U&'…'` literal a backslash escapes the next character.
fn string_end(sql: &str, at: usize) -> usize {
    let bytes = sql.as_bytes();
    let escapes = escaped(sql, at);
    let mut end = at + 1;
    while end < bytes.len() {
        match bytes[end] {
            b'\\' if escapes => end = next_char(sql, end + 1),
            b'\'' if bytes.get(end + 1) == Some(&b'\'') => end += 2,
            b'\'' => return end + 1,
            _ => end += 1,
        }
    }
    bytes.len()
}

/// The end of the quoted identifier at `at`; `""` is a quote inside it.
fn identifier_end(sql: &str, at: usize) -> usize {
    let bytes = sql.as_bytes();
    let escapes = escaped(sql, at);
    let mut end = at + 1;
    while end < bytes.len() {
        match bytes[end] {
            b'\\' if escapes => end = next_char(sql, end + 1),
            b'"' if bytes.get(end + 1) == Some(&b'"') => end += 2,
            b'"' => return end + 1,
            _ => end += 1,
        }
    }
    bytes.len()
}

/// True for a string or identifier with backslash escapes: `E'…'`, `e'…'`,
/// `U&'…'` and `U&"…"`.
fn escaped(sql: &str, at: usize) -> bool {
    let bytes = sql.as_bytes();
    let before = |offset: usize| bytes.get(at.wrapping_sub(offset)).copied();
    let is_e = before(1).is_some_and(|byte| byte == b'E' || byte == b'e')
        && !before(2).is_some_and(is_tag);
    let is_u =
        before(1) == Some(b'&') && before(2).is_some_and(|byte| byte == b'U' || byte == b'u');
    is_e || is_u
}

/// The end of the `--` comment at `at`.
fn line_end(sql: &str, at: usize) -> usize {
    sql[at..].find('\n').map_or(sql.len(), |found| at + found)
}

/// The end of the `/* … */` comment at `at`; PostgreSQL nests them.
fn block_end(sql: &str, at: usize) -> usize {
    let bytes = sql.as_bytes();
    let (mut depth, mut end) = (0usize, at);
    while end + 1 < bytes.len() {
        match (bytes[end], bytes[end + 1]) {
            (b'/', b'*') => {
                depth += 1;
                end += 2;
            }
            (b'*', b'/') if depth > 0 => {
                depth -= 1;
                end += 2;
                if depth == 0 {
                    return end;
                }
            }
            _ => end += 1,
        }
    }
    bytes.len()
}

/// The index after the character that starts at `at`.
fn next_char(sql: &str, at: usize) -> usize {
    let mut end = at + 1;
    while !sql.is_char_boundary(end) {
        end += 1;
    }
    end
}

/// One parameter value, sent in the text format the server's input function
/// of the parameter's type reads. It is bound, never part of the SQL text.
#[derive(Debug)]
pub(crate) struct Param<'a>(pub &'a Value);

impl ToSql for Param<'_> {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        let text = match self.0 {
            Value::Null => return Ok(IsNull::Yes),
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Bool(on) => if *on { "true" } else { "false" }.to_owned(),
            // A list or record goes as its JSON text (`$row::json`, `json_populate_record`).
            Value::Array(_) | Value::Object(_) => self.0.to_string(),
        };
        out.extend_from_slice(text.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    fn to_sql_checked(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        self.to_sql(ty, out)
    }

    fn encode_format(&self, _ty: &Type) -> Format {
        Format::Text
    }
}
