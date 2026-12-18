//! One condition of a `where:` text (`where_.rs`).

use serde_json::{Map, Value, json};

use super::super::lex::Token;
use super::{Parser, Side};

impl Parser<'_> {
    pub(super) fn cond(&mut self) -> Result<Map<String, Value>, String> {
        let left = self.side()?;
        let negated = self.word("NOT") && {
            self.at += 1;
            true
        };
        let op = match self.next()? {
            Token::Op(o) => o,
            Token::Word(w) => w.to_ascii_uppercase(),
            other => return Err(format!("where: expected a comparison, found `{other}`")),
        };
        let mut c = match op.as_str() {
            "IN" => self.list(left, negated)?,
            sym => {
                let name = comparison(sym, negated)?;
                let right = self.side()?;
                self.compare(left, name, right)?
            }
        };
        self.options(&mut c)?;
        Ok(c)
    }

    /// `IGNORE_CASE` and `WILDCARDS STAR|GLOB` after a condition.
    fn options(&mut self, c: &mut Map<String, Value>) -> Result<(), String> {
        loop {
            if self.word("IGNORE_CASE") {
                self.at += 1;
                c.insert("ignoreCase".into(), json!(true));
            } else if self.word("WILDCARDS") {
                self.at += 1;
                let mode = match self.next()? {
                    Token::Word(w) if w.eq_ignore_ascii_case("STAR") => "star",
                    Token::Word(w) if w.eq_ignore_ascii_case("GLOB") => "glob",
                    other => return Err(format!("where: WILDCARDS STAR or GLOB, found `{other}`")),
                };
                c.insert("wildcards".into(), json!(mode));
            } else if self.word("CATEGORIES") {
                self.at += 1;
                c.insert("categories".into(), Value::Array(self.texts()?));
            } else {
                return Ok(());
            }
        }
    }

    /// `("a", "b")`: a list of texts.
    fn texts(&mut self) -> Result<Vec<Value>, String> {
        self.expect(&Token::Open)?;
        let mut out = Vec::new();
        loop {
            match self.next()? {
                Token::Text(t) => out.push(json!(t)),
                other => return Err(format!("where: CATEGORIES takes texts, found `{other}`")),
            }
            match self.next()? {
                Token::Comma => {}
                Token::Close => return Ok(out),
                other => return Err(format!("where: expected `,` or `)`, found `{other}`")),
            }
        }
    }

    /// `Column [NOT] IN ("a", "b")`.
    fn list(&mut self, left: Side, negated: bool) -> Result<Map<String, Value>, String> {
        let Side::Column(column, as_kind) = left else {
            return Err("where: IN reads a column: `Column IN (…)`".into());
        };
        self.expect(&Token::Open)?;
        let mut values = Vec::new();
        let mut numbers = true;
        loop {
            match self.next()? {
                Token::Number(n) => values.push(json!(n)),
                Token::Text(t) => {
                    numbers = false;
                    values.push(json!(t));
                }
                other => return Err(format!("where: IN takes literals, found `{other}`")),
            }
            match self.next()? {
                Token::Comma => {}
                Token::Close => break,
                other => return Err(format!("where: expected `,` or `)`, found `{other}`")),
            }
        }
        let mut c = Map::new();
        c.insert("column".into(), json!(column));
        c.insert("op".into(), json!(if negated { "notIn" } else { "in" }));
        if as_kind.unwrap_or(if numbers { "number" } else { "text" }) == "number" {
            c.insert("compare".into(), json!("number"));
        }
        c.insert("values".into(), Value::Array(values));
        Ok(c)
    }

    /// A comparison of a column (or a difference) with a literal or a field;
    /// written the other way round, it is turned.
    fn compare(&self, left: Side, op: &str, right: Side) -> Result<Map<String, Value>, String> {
        let (left, op, right) = match (&left, &right) {
            (Side::Column(..) | Side::Diff(..) | Side::Len(_), _) => (left, op.to_owned(), right),
            (_, Side::Column(..) | Side::Diff(..) | Side::Len(_))
                if matches!(op, "eq" | "ne" | "lt" | "le" | "gt" | "ge") =>
            {
                (right, mirror(op).to_owned(), left)
            }
            _ => return Err("where: a condition reads a column of the row".into()),
        };
        let (mut c, mut kind) = left_side(left);
        c.insert("op".into(), json!(op));
        match right {
            Side::Number(n) => {
                kind = kind.or(Some("number"));
                c.insert("value".into(), json!(n));
            }
            Side::Text(t) => {
                kind = kind.or(Some("text"));
                c.insert("value".into(), json!(t));
            }
            Side::Field(f) => {
                let ordered = matches!(op.as_str(), "lt" | "le" | "gt" | "ge");
                if kind.is_none() && (ordered || (self.numeric)(f.trim_start_matches('@'))) {
                    kind = Some("number");
                }
                c.insert("field".into(), json!(f));
            }
            Side::Column(..) | Side::Diff(..) | Side::Len(_) => {
                return Err(
                    "where: a condition compares a column with a literal or a $field".into(),
                );
            }
        }
        if kind == Some("number") && !c.contains_key("pre") {
            c.insert("compare".into(), json!("number"));
        }
        Ok(c)
    }
}

/// The condition's column (and difference) and the comparison it implies.
fn left_side(left: Side) -> (Map<String, Value>, Option<&'static str>) {
    let mut c = Map::new();
    match left {
        Side::Column(column, as_kind) => {
            c.insert("column".into(), json!(column));
            (c, as_kind)
        }
        Side::Diff(pre, column, of) => {
            c.insert("column".into(), json!(column));
            c.insert("pre".into(), json!(pre));
            c.insert("of".into(), json!(of));
            (c, Some("number"))
        }
        Side::Len(column) => {
            c.insert("column".into(), json!(column));
            c.insert("pre".into(), json!("len"));
            (c, Some("number"))
        }
        Side::Field(_) | Side::Number(_) | Side::Text(_) => (c, None),
    }
}

/// The comparison `op` (a symbol or a text word) names; `NOT` only before text words.
fn comparison(op: &str, negated: bool) -> Result<&'static str, String> {
    Ok(match (op, negated) {
        ("=", false) => "eq",
        ("<>" | "!=", false) => "ne",
        ("<", false) => "lt",
        ("<=", false) => "le",
        (">", false) => "gt",
        (">=", false) => "ge",
        ("CONTAINS", false) => "contains",
        ("CONTAINS", true) => "notContains",
        ("BEGINS_WITH", false) => "beginsWith",
        ("ENDS_WITH", false) => "endsWith",
        (_, true) => {
            return Err(format!(
                "where: NOT {op} is no condition; write NOT (… {op} …)"
            ));
        }
        (other, false) => return Err(format!("where: no comparison `{other}`")),
    })
}

fn mirror(op: &str) -> &str {
    match op {
        "lt" => "gt",
        "le" => "ge",
        "gt" => "lt",
        "ge" => "le",
        other => other,
    }
}
