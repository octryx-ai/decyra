//! Recursive descent over the tokens, with spreadsheet precedence: unary
//! `-`, then `^`, `* /`, `+ -`, `&`, comparisons; binary operators group
//! from the left.

mod readable;

use crate::lexer::{self, Error, Op, Tok, Token};

/// A parsed formula. `col` is where the expression starts; for a binary
/// operation it is the operator's column.
pub struct Expr {
    pub col: usize,
    pub kind: Kind,
}

pub enum Kind {
    Number(String),
    Text(String),
    Bool(bool),
    Path(Vec<String>),
    Neg(Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

/// Binary operators, from the loosest to the tightest binding.
const LEVELS: [&[Op]; 5] = [
    &[Op::Eq, Op::Ne, Op::Lt, Op::Le, Op::Gt, Op::Ge],
    &[Op::Concat],
    &[Op::Add, Op::Sub],
    &[Op::Mul, Op::Div],
    &[Op::Pow],
];

/// Nesting of parentheses, calls and signs; bounds the recursion (the
/// translation refuses most formulas this deep anyway).
const MAX_DEPTH: usize = 32;

pub fn parse(formula: &str) -> Result<Expr, Error> {
    parse_tokens(lexer::tokens(formula)?)
}

pub(crate) fn parse_tokens(tokens: Vec<Token>) -> Result<Expr, Error> {
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    let expr = parser.expression()?;
    match parser.peek() {
        Tok::End => Ok(expr),
        found => Err(Error::new(parser.col(), format!("unexpected {found}"))),
    }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.at].tok
    }

    fn col(&self) -> usize {
        self.tokens[self.at].col
    }

    /// Moves to the next token; `End` is never passed.
    fn advance(&mut self) {
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
    }

    fn expected(&self, what: &str) -> Error {
        Error::new(
            self.col(),
            format!("expected {what}, found {}", self.peek()),
        )
    }

    /// Runs `f` one nesting level deeper.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        if self.depth == MAX_DEPTH {
            return Err(Error::too_complex(self.col()));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    fn binary(&mut self, level: usize) -> Result<Expr, Error> {
        let Some(ops) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        loop {
            let col = self.col();
            let op = match *self.peek() {
                Tok::Op(op) if ops.contains(&op) => Some(op),
                Tok::Percent if ops.contains(&Op::Mul) => None,
                _ if ops.contains(&Op::Eq) && self.word("in") => None,
                _ => break,
            };
            self.advance();
            let right = self.binary(level + 1)?;
            left = match op {
                Some(op) => Expr {
                    col,
                    kind: Kind::Binary(op, Box::new(left), Box::new(right)),
                },
                None if ops.contains(&Op::Mul) => Expr::call(col, "MOD", vec![left, right]),
                None => Expr::call(col, "@in", vec![left, right]),
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        if *self.peek() != Tok::Op(Op::Sub) {
            let value = self.primary()?;
            return self.methods(value);
        }
        let col = self.col();
        self.advance();
        let operand = self.nested(Self::unary)?;
        Ok(Expr {
            col,
            kind: Kind::Neg(Box::new(operand)),
        })
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let col = self.col();
        if self.prefix("if") {
            return self.nested(Self::conditional);
        }
        let tok = self.peek().clone();
        if !matches!(
            tok,
            Tok::Number(_) | Tok::Text(_) | Tok::Name(_) | Tok::Open
        ) {
            return Err(self.expected("a value"));
        }
        self.advance();
        let kind = match tok {
            Tok::Number(text) => Kind::Number(text),
            Tok::Text(text) => Kind::Text(text),
            Tok::Name(name) if *self.peek() == Tok::Open => {
                self.advance();
                Kind::Call(name, self.nested(Self::arguments)?)
            }
            Tok::Name(name) => self.path(name)?,
            _ => {
                let inner = self.nested(Self::expression)?;
                return self.close().map(|()| inner);
            }
        };
        Ok(Expr { col, kind })
    }

    fn close(&mut self) -> Result<(), Error> {
        if *self.peek() != Tok::Close {
            return Err(self.expected("`)`"));
        }
        self.advance();
        Ok(())
    }

    /// `a.b.c`; a single `TRUE` or `FALSE` (any case) is a boolean.
    fn path(&mut self, first: String) -> Result<Kind, Error> {
        let mut segments = vec![first];
        while *self.peek() == Tok::Dot && !self.method_ahead() {
            self.advance();
            let Tok::Name(name) = self.peek().clone() else {
                return Err(self.expected("a name after `.`"));
            };
            self.advance();
            segments.push(name);
        }
        if let [single] = segments.as_slice() {
            match single.to_ascii_uppercase().as_str() {
                "TRUE" => return Ok(Kind::Bool(true)),
                "FALSE" => return Ok(Kind::Bool(false)),
                _ => {}
            }
        }
        Ok(Kind::Path(segments))
    }

    /// The arguments after `(`, up to and including `)`.
    fn arguments(&mut self) -> Result<Vec<Expr>, Error> {
        let mut args = Vec::new();
        if *self.peek() == Tok::Close {
            self.advance();
            return Ok(args);
        }
        loop {
            args.push(self.expression()?);
            match self.peek() {
                Tok::Comma => self.advance(),
                Tok::Close => {
                    self.advance();
                    return Ok(args);
                }
                _ => return Err(self.expected("`,` or `)`")),
            }
        }
    }
}
