//! Alternative spellings lower to the same formula tree. Keywords are
//! contextual so fields, variables and calls keep their original meaning.
use super::{Error, Expr, Kind, Parser, Tok};

impl Expr {
    pub(super) fn call(col: usize, name: &str, args: Vec<Self>) -> Self {
        Self {
            col,
            kind: Kind::Call(name.to_owned(), args),
        }
    }
}

impl Parser {
    pub(super) fn word(&self, word: &str) -> bool {
        matches!(self.peek(), Tok::Name(s) if s.eq_ignore_ascii_case(word))
    }

    // A guard may continue after a parenthesized term. Only a top-level
    // then belongs to this conditional. Keep IF(a,b,c) and a variable
    // called if in e.g. "if - 1" available to legacy formulas.
    pub(super) fn prefix(&self, word: &str) -> bool {
        if !self.word(word) {
            return false;
        }
        let rest = &self.tokens[self.at + 1..];
        match rest.first().map(|t| &t.tok) {
            Some(Tok::Name(_) | Tok::Number(_) | Tok::Text(_)) => true,
            Some(Tok::Open | Tok::Op(super::Op::Sub)) if word == "if" => {
                let mut depth = 0;
                let mut first_group = matches!(rest[0].tok, Tok::Open);
                for (i, token) in rest.iter().enumerate() {
                    match &token.tok {
                        Tok::Open => depth += 1,
                        Tok::Close | Tok::Comma if depth == 0 => break,
                        Tok::Close => {
                            depth -= 1;
                            if depth == 0 {
                                first_group = false;
                            }
                        }
                        Tok::Comma if depth == 1 && first_group => break,
                        Tok::Name(_) if i > 0 && rest[i - 1].tok == Tok::Dot => {}
                        Tok::Name(s) if depth == 0 && s.eq_ignore_ascii_case("then") => {
                            return true;
                        }
                        Tok::Name(s) if depth == 0 && s.eq_ignore_ascii_case("else") => break,
                        _ => {}
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn conditional(&mut self) -> Result<Expr, Error> {
        let col = self.col();
        self.advance();
        let condition = self.expression()?;
        if !self.word("then") {
            return Err(self.expected("`then`"));
        }
        self.advance();
        let yes = self.expression()?;
        if !self.word("else") {
            return Err(self.expected("`else`"));
        }
        self.advance();
        let no = self.expression()?;
        Ok(Expr::call(col, "IF", vec![condition, yes, no]))
    }

    pub(super) fn expression(&mut self) -> Result<Expr, Error> {
        self.logic(0)
    }

    fn logic(&mut self, level: usize) -> Result<Expr, Error> {
        let Some(&name) = ["OR", "AND"].get(level) else {
            if self.prefix("not") {
                let col = self.col();
                self.advance();
                let test = self.nested(|p| p.logic(level))?;
                return Ok(Expr::call(col, "NOT", vec![test]));
            }
            return self.binary(0);
        };
        let first = self.logic(level + 1)?;
        if !self.word(name) {
            return Ok(first);
        }
        let col = self.col();
        let mut args = vec![first];
        while self.word(name) {
            self.advance();
            args.push(self.logic(level + 1)?);
        }
        Ok(Expr::call(col, name, args))
    }

    pub(super) fn method_ahead(&self) -> bool {
        *self.peek() == Tok::Dot
            && matches!(
                self.tokens.get(self.at + 2).map(|t| &t.tok),
                Some(Tok::Open)
            )
    }

    pub(super) fn methods(&mut self, mut value: Expr) -> Result<Expr, Error> {
        let mut count = 0;
        while self.method_ahead() {
            count += 1;
            if count > super::MAX_DEPTH {
                return Err(Error::too_complex(self.col()));
            }
            self.advance();
            let col = self.col();
            let Tok::Name(name) = self.peek() else {
                return Err(self.expected("a method name"));
            };
            let (target, arity) = match name.to_ascii_lowercase().as_str() {
                "startswith" => ("STARTS_WITH", 1),
                "endswith" => ("ENDS_WITH", 1),
                "contains" => ("CONTAINS", 1),
                "trim" => ("TRIM", 0),
                "split" => ("SPLIT", 1),
                "count" => ("COUNT", 0),
                "map" => ("MAP", 2),
                "filter" => ("FILTER", 2),
                "exists" => ("@exists", 2),
                "all" => ("@all", 2),
                _ => return Err(Error::new(col, format!("unknown method {name}"))),
            };
            self.advance();
            self.advance();
            let mut args = self.nested(Self::arguments)?;
            if args.len() != arity {
                return Err(Error::new(
                    col,
                    format!("{target} expects {arity} arguments"),
                ));
            }
            if arity == 2 {
                args = vec![Expr::call(col, "LAMBDA", args)];
            }
            args.insert(0, value);
            value = Expr::call(col, target, args);
        }
        Ok(value)
    }
}
