//! Splits a formula into tokens, each with its 1-based column (in
//! characters, as an editor counts them).

use std::fmt;

/// A load error at a column of the formula.
#[derive(Debug)]
pub struct Error {
    pub col: usize,
    pub message: String,
}

impl Error {
    pub fn new(col: usize, message: impl Into<String>) -> Self {
        Self {
            col,
            message: message.into(),
        }
    }

    /// Nested or chained deeper than the parser or Rhai accepts.
    pub fn too_complex(col: usize) -> Self {
        Self::new(
            col,
            "the formula is too complex; split it into several formula nodes",
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "formula, column {}: {}", self.col, self.message)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Op {
    Pow,
    Mul,
    Div,
    Add,
    Sub,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Op {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Pow => "^",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Add => "+",
            Self::Sub => "-",
            Self::Concat => "&",
            Self::Eq => "=",
            Self::Ne => "<>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Tok {
    Number(String),
    Text(String),
    Name(String),
    Op(Op),
    Percent,
    Dot,
    Comma,
    Open,
    Close,
    End,
}

impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(text) | Self::Name(text) => write!(f, "`{text}`"),
            Self::Text(text) => write!(f, "text \"{text}\""),
            Self::Op(op) => write!(f, "`{}`", op.symbol()),
            Self::Percent => f.write_str("`%`"),
            Self::Dot => f.write_str("`.`"),
            Self::Comma => f.write_str("`,`"),
            Self::Open => f.write_str("`(`"),
            Self::Close => f.write_str("`)`"),
            Self::End => f.write_str("the end of the formula"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub col: usize,
}

/// The tokens of `formula`, ending with `Tok::End`.
pub fn tokens(formula: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = formula.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let (tok, next) = if c.is_ascii_digit() {
            number(&chars, i)
        } else if c == '"' {
            text(&chars, i)?
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = skip(&chars, i, |c| c.is_ascii_alphanumeric() || c == '_');
            (Tok::Name(chars[i..end].iter().collect()), end)
        } else {
            symbol(&chars, i)?
        };
        out.push(Token { tok, col: i + 1 });
        i = next;
    }
    out.push(Token {
        tok: Tok::End,
        col: chars.len() + 1,
    });
    Ok(out)
}

/// The index of the first character from `from` on that fails `keep`.
fn skip(chars: &[char], from: usize, keep: impl Fn(char) -> bool) -> usize {
    chars[from..]
        .iter()
        .position(|&c| !keep(c))
        .map_or(chars.len(), |n| from + n)
}

/// `12` or `1.5`; a dot without digits after it is not part of the number.
fn number(chars: &[char], i: usize) -> (Tok, usize) {
    let mut end = skip(chars, i, |c| c.is_ascii_digit());
    if chars.get(end) == Some(&'.') && chars.get(end + 1).is_some_and(char::is_ascii_digit) {
        end = skip(chars, end + 1, |c| c.is_ascii_digit());
    }
    (Tok::Number(chars[i..end].iter().collect()), end)
}

/// Text in double quotes; `""` inside is one quote.
fn text(chars: &[char], i: usize) -> Result<(Tok, usize), Error> {
    let mut text = String::new();
    let mut j = i + 1;
    loop {
        match chars.get(j) {
            None => return Err(Error::new(i + 1, "text is missing its closing `\"`")),
            Some('"') if chars.get(j + 1) == Some(&'"') => {
                text.push('"');
                j += 2;
            }
            Some('"') => return Ok((Tok::Text(text), j + 1)),
            Some(&c) => {
                text.push(c);
                j += 1;
            }
        }
    }
}

fn symbol(chars: &[char], i: usize) -> Result<(Tok, usize), Error> {
    let two = |op| (Tok::Op(op), 2);
    let one = |tok| (tok, 1);
    let (tok, len) = match (chars[i], chars.get(i + 1)) {
        ('=', Some('=')) => two(Op::Eq),
        ('!', Some('=')) | ('<', Some('>')) => two(Op::Ne),
        ('%', _) => one(Tok::Percent),
        ('<', Some('=')) => two(Op::Le),
        ('>', Some('=')) => two(Op::Ge),
        ('<', _) => one(Tok::Op(Op::Lt)),
        ('>', _) => one(Tok::Op(Op::Gt)),
        ('=', _) => one(Tok::Op(Op::Eq)),
        ('^', _) => one(Tok::Op(Op::Pow)),
        ('*', _) => one(Tok::Op(Op::Mul)),
        ('/', _) => one(Tok::Op(Op::Div)),
        ('+', _) => one(Tok::Op(Op::Add)),
        ('-', _) => one(Tok::Op(Op::Sub)),
        ('&', _) => one(Tok::Op(Op::Concat)),
        ('.', _) => one(Tok::Dot),
        (',', _) => one(Tok::Comma),
        ('(', _) => one(Tok::Open),
        (')', _) => one(Tok::Close),
        (c, _) => return Err(Error::new(i + 1, format!("unexpected character `{c}`"))),
    };
    Ok((tok, i + len))
}
