//! The words of a matrix filter's condition and output texts.

use std::fmt;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Token {
    /// A column, a keyword or a function name.
    Word(String),
    /// `$Name` (a field of the step's record, as `Name`) or `@Name` (an
    /// earlier output, as `@Name`).
    Var(String),
    /// A number as written.
    Number(String),
    Text(String),
    /// `=`, `<>`, `!=`, `<`, `<=`, `>`, `>=`.
    Op(String),
    Open,
    Close,
    Comma,
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Word(w) | Self::Number(w) | Self::Op(w) => write!(f, "{w}"),
            Self::Var(v) if v.starts_with('@') => write!(f, "{v}"),
            Self::Var(v) => write!(f, "${v}"),
            Self::Text(t) => write!(f, "\"{t}\""),
            Self::Open => write!(f, "("),
            Self::Close => write!(f, ")"),
            Self::Comma => write!(f, ","),
        }
    }
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let (token, next) = match c {
            ' ' | '\t' | '\n' | '\r' => (None, i + 1),
            '(' => (Some(Token::Open), i + 1),
            ')' => (Some(Token::Close), i + 1),
            ',' => (Some(Token::Comma), i + 1),
            '"' | '\'' => {
                let end = (i + 1..chars.len())
                    .find(|&j| chars[j] == c)
                    .ok_or("unclosed text")?;
                (
                    Some(Token::Text(chars[i + 1..end].iter().collect())),
                    end + 1,
                )
            }
            '$' | '@' => var(&chars, i)?,
            '=' | '<' | '>' | '!' => op(&chars, i)?,
            '0'..='9' | '.' => number(&chars, i),
            '-' if chars.get(i + 1).is_some_and(char::is_ascii_digit) => number(&chars, i),
            _ if name_char(c) => {
                let end = run(&chars, i, name_char);
                (Some(Token::Word(chars[i..end].iter().collect())), end)
            }
            other => return Err(format!("unexpected `{other}`")),
        };
        out.extend(token);
        i = next;
    }
    Ok(out)
}

/// The end of the run of characters from `from` that `ok` accepts.
fn run(chars: &[char], from: usize, ok: fn(char) -> bool) -> usize {
    (from..chars.len())
        .find(|&j| !ok(chars[j]))
        .unwrap_or(chars.len())
}

type Lexed = (Option<Token>, usize);

/// `$Name` or `@Name`.
fn var(chars: &[char], i: usize) -> Result<Lexed, String> {
    let end = run(chars, i + 1, name_char);
    if end == i + 1 {
        return Err(format!("`{}` before a name", chars[i]));
    }
    let name: String = chars[i + 1..end].iter().collect();
    let token = if chars[i] == '@' {
        Token::Var(format!("@{name}"))
    } else {
        Token::Var(name)
    };
    Ok((Some(token), end))
}

/// `=`, `<>`, `!=`, `<`, `<=`, `>`, `>=`.
fn op(chars: &[char], i: usize) -> Result<Lexed, String> {
    let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
    let op = if ["<=", ">=", "<>", "!="].contains(&two.as_str()) {
        two
    } else {
        chars[i].to_string()
    };
    if op == "!" {
        return Err("`!` alone is no comparison; `!=` or `<>`".into());
    }
    let next = i + op.chars().count();
    Ok((Some(Token::Op(op)), next))
}

/// A number as written.
fn number(chars: &[char], i: usize) -> Lexed {
    let end = run(chars, i + 1, |d| {
        d.is_ascii_digit() || matches!(d, '.' | 'e' | 'E')
    });
    (Some(Token::Number(chars[i..end].iter().collect())), end)
}
