//! `where:` of a matrix filter written as one condition text, read into
//! the groups of conditions of today's form (`when`, a list of groups: a
//! row passes when every condition of one group holds).
//!
//! ```text
//! Timestamp < $Timestamp AND SCA_StatusReasonType IN ("0", "1") AND FraudMark = 0
//! POSDIFF($Timestamp, LastUse) <= 604800 OR EMailAddress ENDS_WITH $Domain IGNORE_CASE
//! ```
//!
//! A bare name is a column of the row, `$Name` a field of the step's
//! record (`field`), `@Name` an earlier filter's output; `"…"` is text,
//! `12` a number (compared as numbers). `POSDIFF($of, Column)` and
//! `ABSDIFF(Column, $of)` are the differences of today's `pre`. A number
//! literal, a `$field` of a declared number type and `<`, `<=`, `>`, `>=`
//! with a `$field` compare as numbers, anything else as text; `NUMBER(…)`
//! or `TEXT(…)` around the column says it. `IGNORE_CASE` and `WILDCARDS STAR|GLOB` after a condition
//! set its options. `AND`, `OR`, `NOT` and parentheses combine.

use serde_json::{Map, Value, json};

use super::lex::{Token, tokens};

mod cond;

/// What a variable's declared type makes it: a number or not.
pub type Numeric<'a> = &'a dyn Fn(&str) -> bool;

/// The groups of conditions of `text` (`when`).
pub fn when(text: &str, numeric: Numeric<'_>) -> Result<Vec<Vec<Value>>, String> {
    let mut p = Parser {
        tokens: tokens(text)?,
        at: 0,
        numeric,
    };
    let tree = p.or()?;
    if p.at < p.tokens.len() {
        return Err(format!("where: unexpected `{}`", p.tokens[p.at]));
    }
    Ok(dnf(tree, false))
}

pub(super) enum Tree {
    Cond(Map<String, Value>),
    And(Vec<Tree>),
    Or(Vec<Tree>),
    Not(Box<Tree>),
}

/// The groups of a condition tree, with `NOT` pushed onto the conditions.
fn dnf(tree: Tree, negate: bool) -> Vec<Vec<Value>> {
    match (tree, negate) {
        (Tree::Cond(c), false) => vec![vec![Value::Object(c)]],
        (Tree::Cond(c), true) => vec![vec![Value::Object(inverted(c))]],
        (Tree::Not(t), n) => dnf(*t, !n),
        (Tree::And(parts), false) | (Tree::Or(parts), true) => {
            parts.into_iter().fold(vec![Vec::new()], |groups, part| {
                let next = dnf(part, negate);
                let mut out = Vec::new();
                for g in &groups {
                    for h in &next {
                        out.push(g.iter().chain(h).cloned().collect());
                    }
                }
                out
            })
        }
        (Tree::Or(parts), false) | (Tree::And(parts), true) => parts
            .into_iter()
            .flat_map(|part| dnf(part, negate))
            .collect(),
    }
}

/// A condition with its comparison turned around (`NOT`).
fn inverted(mut c: Map<String, Value>) -> Map<String, Value> {
    let op = c.get("op").and_then(Value::as_str).unwrap_or_default();
    let flipped = match op {
        "eq" => "ne",
        "ne" => "eq",
        "lt" => "ge",
        "ge" => "lt",
        "le" => "gt",
        "gt" => "le",
        "in" => "notIn",
        "notIn" => "in",
        "contains" => "notContains",
        "notContains" => "contains",
        other => other,
    };
    c.insert("op".into(), json!(flipped));
    c
}

pub(super) struct Parser<'n> {
    tokens: Vec<Token>,
    pub(super) at: usize,
    pub(super) numeric: Numeric<'n>,
}

/// One side of a comparison.
pub(super) enum Side {
    Column(String, Option<&'static str>),
    Diff(&'static str, String, String),
    /// `LEN(Column)`: the length of the column's text.
    Len(String),
    Field(String),
    Number(String),
    Text(String),
}

impl Parser<'_> {
    pub(super) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    pub(super) fn word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Token::Word(x)) if x.eq_ignore_ascii_case(w))
    }

    pub(super) fn next(&mut self) -> Result<Token, String> {
        let t = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or("where: the condition ends too early")?;
        self.at += 1;
        Ok(t)
    }

    pub(super) fn expect(&mut self, t: &Token) -> Result<(), String> {
        let got = self.next()?;
        if &got == t {
            Ok(())
        } else {
            Err(format!("where: expected `{t}`, found `{got}`"))
        }
    }

    fn or(&mut self) -> Result<Tree, String> {
        let mut parts = vec![self.and()?];
        while self.word("OR") {
            self.at += 1;
            parts.push(self.and()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Tree::Or(parts)
        })
    }

    fn and(&mut self) -> Result<Tree, String> {
        let mut parts = vec![self.not()?];
        while self.word("AND") {
            self.at += 1;
            parts.push(self.not()?);
        }
        Ok(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Tree::And(parts)
        })
    }

    fn not(&mut self) -> Result<Tree, String> {
        if self.word("NOT") {
            self.at += 1;
            return Ok(Tree::Not(Box::new(self.not()?)));
        }
        if self.peek() == Some(&Token::Open) {
            self.at += 1;
            let inner = self.or()?;
            self.expect(&Token::Close)?;
            return Ok(inner);
        }
        self.cond().map(Tree::Cond)
    }

    pub(super) fn side(&mut self) -> Result<Side, String> {
        match self.next()? {
            Token::Number(n) => Ok(Side::Number(n)),
            Token::Text(t) => Ok(Side::Text(t)),
            Token::Var(v) => Ok(Side::Field(v)),
            Token::Word(w) if self.peek() == Some(&Token::Open) => self.call(&w),
            Token::Word(w) => Ok(Side::Column(w, None)),
            other => Err(format!("where: unexpected `{other}`")),
        }
    }

    /// `POSDIFF($of, Column)`, `ABSDIFF(Column, $of)`, `NUMBER(Column)`, `TEXT(Column)`.
    fn call(&mut self, name: &str) -> Result<Side, String> {
        self.expect(&Token::Open)?;
        let upper = name.to_ascii_uppercase();
        let side = match upper.as_str() {
            "POSDIFF" | "ABSDIFF" => {
                let (a, b) = (self.next()?, self.next_after_comma()?);
                let Some((of, column)) = diff_parts(&upper, a, b) else {
                    return Err(format!(
                        "where: {upper}(…) takes `$field, Column` (POSDIFF) or `Column, $field` (ABSDIFF)"
                    ));
                };
                let pre = if upper == "POSDIFF" {
                    "posDiff"
                } else {
                    "absDiff"
                };
                Side::Diff(pre, column, of)
            }
            "LEN" => match self.next()? {
                Token::Word(c) => Side::Len(c),
                other => return Err(format!("where: LEN(…) takes a column, found `{other}`")),
            },
            "NUMBER" | "TEXT" => match self.next()? {
                Token::Word(c) => {
                    Side::Column(c, Some(if upper == "NUMBER" { "number" } else { "text" }))
                }
                other => return Err(format!("where: {upper}(…) takes a column, found `{other}`")),
            },
            "MINUTES" | "HOURS" | "DAYS" | "WEEKS" => self.duration(&upper)?,
            _ => {
                return Err(format!(
                    "where: no function {upper}; POSDIFF, ABSDIFF, LEN, NUMBER, TEXT, MINUTES, HOURS, DAYS, WEEKS"
                ));
            }
        };
        self.expect(&Token::Close)?;
        Ok(side)
    }

    /// A time-span function `MINUTES/HOURS/DAYS/WEEKS(<number>)` as a folded
    /// number of seconds on the right of a comparison.
    fn duration(&mut self, upper: &str) -> Result<Side, String> {
        let k = match upper {
            "MINUTES" => 60,
            "HOURS" => 3600,
            "DAYS" => 86_400,
            _ => 604_800,
        };
        match self.next()? {
            Token::Number(n) => Ok(Side::Number(duration_text(upper, &n, k)?)),
            other => Err(format!("where: {upper}(…) takes a number, found `{other}`")),
        }
    }

    fn next_after_comma(&mut self) -> Result<Token, String> {
        self.expect(&Token::Comma)?;
        self.next()
    }
}

/// `$of` and the column of `POSDIFF($of, Column)` or `ABSDIFF(Column, $of)`
/// (`ABSDIFF` either way round).
fn diff_parts(upper: &str, a: Token, b: Token) -> Option<(String, String)> {
    match (a, b) {
        (Token::Var(of), Token::Word(c)) => Some((of, c)),
        (Token::Word(c), Token::Var(of)) if upper == "ABSDIFF" => Some((of, c)),
        _ => None,
    }
}

/// A time-span function `k` seconds times its number literal, folded: an
/// integer stays an integer, a decimal stays a decimal.
#[allow(
    clippy::cast_precision_loss,
    reason = "k is one of four small constants"
)]
fn duration_text(name: &str, n: &str, k: i64) -> Result<String, String> {
    let t = n.replace('_', "");
    if t.contains(['.', 'e', 'E']) {
        let v = t
            .parse::<f64>()
            .map_err(|_| format!("where: {name}(…) takes a number"))?
            * k as f64;
        Ok(if v.fract() == 0.0 {
            format!("{v:.1}")
        } else {
            format!("{v}")
        })
    } else {
        let v = t
            .parse::<i64>()
            .map_err(|_| format!("where: {name}(…) takes a number"))?
            .checked_mul(k)
            .ok_or_else(|| format!("where: {name}(…) is too large"))?;
        Ok(v.to_string())
    }
}
