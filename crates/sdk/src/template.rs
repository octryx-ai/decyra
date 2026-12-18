//! Value templates: strings containing `${…}` are Rhai expressions,
//! everything else is literal. Compiled once per bundle.

use std::time::Instant;

use rhai::{AST, Scope};
use serde_json::Value;

use crate::scripts::Scripts;

pub enum Template {
    Literal(Value),
    Expr(Box<AST>),
    Array(Vec<Template>),
    Object(Vec<(String, Template)>),
}

impl Template {
    pub fn compile(scripts: &Scripts, value: &Value) -> Result<Self, String> {
        Ok(match value {
            Value::String(text) if text.contains("${") => {
                Self::Expr(Box::new(compile_text(scripts, text)?))
            }
            Value::Array(items) => Self::Array(
                items
                    .iter()
                    .map(|item| Self::compile(scripts, item))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(map) => Self::Object(
                map.iter()
                    .map(|(key, item)| Ok((key.clone(), Self::compile(scripts, item)?)))
                    .collect::<Result<_, String>>()?,
            ),
            literal => Self::Literal(literal.clone()),
        })
    }

    pub fn eval(
        &self,
        scripts: &Scripts,
        scope: &mut Scope,
        deadline: Instant,
    ) -> Result<Value, String> {
        Ok(match self {
            Self::Literal(value) => value.clone(),
            Self::Expr(ast) => scripts.eval(ast, scope, deadline)?,
            Self::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|t| t.eval(scripts, scope, deadline))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, t)| Ok((key.clone(), t.eval(scripts, scope, deadline)?)))
                    .collect::<Result<_, String>>()?,
            ),
        })
    }

    /// The value as a script value: literals as tables, expressions as
    /// they evaluate, lists and maps of both as Rhai arrays and maps.
    pub fn eval_dynamic(
        &self,
        scripts: &Scripts,
        scope: &mut Scope,
        deadline: Instant,
    ) -> Result<rhai::Dynamic, String> {
        Ok(match self {
            Self::Literal(value) => crate::Table::of(value),
            Self::Expr(ast) => scripts.eval_dynamic(ast, scope, deadline)?,
            Self::Array(items) => rhai::Dynamic::from_array(
                (items.iter())
                    .map(|t| t.eval_dynamic(scripts, scope, deadline))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Object(entries) => rhai::Dynamic::from_map(
                (entries.iter())
                    .map(|(key, t)| Ok((key.into(), t.eval_dynamic(scripts, scope, deadline)?)))
                    .collect::<Result<_, String>>()?,
            ),
        })
    }

    /// Source texts of all expressions, for reference checks.
    pub fn sources(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::String(text) if text.contains("${") => out.push(text.clone()),
            Value::Array(items) => items.iter().for_each(|item| Self::sources(item, out)),
            Value::Object(map) => map.values().for_each(|item| Self::sources(item, out)),
            _ => {}
        }
    }
}

/// `"${expr}"` keeps the expression's type; anything else becomes a string
/// through a Rhai interpolated string. An expression may hold strings of its
/// own, also backtick strings with `${…}`; `\${` is a literal `${`.
fn compile_text(scripts: &Scripts, text: &str) -> Result<AST, String> {
    let parts = split(text).ok_or_else(|| format!("expression '{text}': unclosed '${{'"))?;
    let source = match parts.as_slice() {
        [Part::Expr(inner)] => (*inner).to_owned(),
        _ => interpolated(&parts),
    };
    scripts
        .compile_expression(&source)
        .map_err(|e| format!("expression '{text}': {e}"))
}

enum Part<'a> {
    Text(&'a str),
    Expr(&'a str),
}

/// Literal text and `${…}` expressions in order; `None` when one is not
/// closed.
fn split(text: &str) -> Option<Vec<Part<'_>>> {
    let bytes = text.as_bytes();
    let (mut parts, mut from, mut i) = (Vec::new(), 0, 0);
    while i + 1 < bytes.len() {
        let escaped = i > 0 && bytes[i - 1] == b'\\';
        if bytes[i] == b'$' && bytes[i + 1] == b'{' && !escaped {
            let end = closing(bytes, i + 2)?;
            if from < i {
                parts.push(Part::Text(&text[from..i]));
            }
            parts.push(Part::Expr(&text[i + 2..end]));
            (from, i) = (end + 1, end + 1);
        } else {
            i += 1;
        }
    }
    if from < text.len() {
        parts.push(Part::Text(&text[from..]));
    }
    Some(parts)
}

/// A Rhai backtick string: text verbatim (a backtick doubled), expressions
/// interpolated.
fn interpolated(parts: &[Part<'_>]) -> String {
    let mut source = String::from("`");
    for part in parts {
        match part {
            Part::Text(text) => source.push_str(&text.replace('`', "``")),
            Part::Expr(expr) => source.extend(["${", expr, "}"]),
        }
    }
    source.push('`');
    source
}

/// Index of the `}` that closes an expression whose body starts at `i`;
/// braces of blocks and maps and everything in strings are skipped.
fn closing(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(i),
            b'}' => depth -= 1,
            quote @ (b'"' | b'\'') => i = escaped_end(bytes, i + 1, quote)?,
            b'`' => i = backtick_end(bytes, i + 1)?,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Index of the `quote` that ends a string with backslash escapes.
fn escaped_end(bytes: &[u8], mut i: usize, quote: u8) -> Option<usize> {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b if b == quote => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Index of the backtick that ends a backtick string: a doubled backtick is
/// text, `\${` is text, `${…}` nests an expression.
fn backtick_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    while i < bytes.len() {
        match (bytes[i], bytes.get(i + 1)) {
            (b'`', Some(b'`')) | (b'\\', Some(b'$')) => i += 1,
            (b'`', _) => return Some(i),
            (b'$', Some(b'{')) => i = closing(bytes, i + 2)?,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Node ids referenced as `nodes.<id>` in an expression source.
pub fn referenced_nodes(source: &str) -> Vec<&str> {
    source
        .match_indices("nodes.")
        .filter(|(at, _)| {
            *at == 0 || {
                let before = source.as_bytes()[at - 1];
                !before.is_ascii_alphanumeric() && before != b'_'
            }
        })
        .map(|(at, _)| {
            let rest = &source[at + "nodes.".len()..];
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .filter(|id| !id.is_empty())
        .collect()
}
