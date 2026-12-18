//! Rules as text: `IF <cond> THEN <out> IS <term> [WITH <weight>] [AND
//! <out> IS <term> [WITH <weight>]…]`. A condition is `var IS [NOT] term`,
//! combined with `AND`, `OR`, `NOT` and parentheses; `AND` binds tighter
//! than `OR`. Keywords in any case; names as declared, in double quotes
//! when they hold other characters than letters, digits and `_.-+`
//! (`"¬high"`, `\"` and `\\` inside). A single `WITH` after the last of
//! several consequents weighs them all.

/// A condition over input terms.
#[derive(Debug, PartialEq)]
pub enum Cond {
    Is {
        var: String,
        term: String,
        not: bool,
    },
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
    Not(Box<Cond>),
}

#[derive(Debug, PartialEq)]
pub struct Rule {
    pub cond: Cond,
    /// (output variable, term, weight as written before `weightScale`)
    pub then: Vec<(String, String, Option<f64>)>,
}

/// A token and whether it was quoted (a quoted token is always a name).
type Token = (String, bool);

pub fn parse(text: &str) -> Result<Rule, String> {
    let tokens = tokens(text)?;
    let mut p = Parser { tokens, at: 0 };
    p.keyword("IF")?;
    let cond = p.or()?;
    p.keyword("THEN")?;
    let mut then = vec![p.consequent()?];
    while p.take("AND") {
        then.push(p.consequent()?);
    }
    let last = then.len() - 1;
    if last > 0 && then[..last].iter().all(|t| t.2.is_none()) {
        let weight = then[last].2;
        for t in &mut then {
            t.2 = weight;
        }
    }
    if let Some((rest, _)) = p.tokens.get(p.at) {
        return Err(format!("unexpected '{rest}' after the rule"));
    }
    Ok(Rule { cond, then })
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() || "_.-+".contains(c) {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            out.push((std::mem::take(&mut word), false));
        }
        match c {
            '(' | ')' => out.push((c.to_string(), false)),
            '"' => out.push((quoted(&mut chars)?, true)),
            c if c.is_whitespace() => {}
            c => return Err(format!("unexpected character '{c}'")),
        }
    }
    if !word.is_empty() {
        out.push((word, false));
    }
    Ok(out)
}

/// A quoted name after its opening `"`: `\"` and `\\` escape.
fn quoted(chars: &mut std::str::Chars<'_>) -> Result<String, String> {
    let mut name = String::new();
    loop {
        match chars.next() {
            None => return Err("a quoted name is not closed".into()),
            Some('"') if !name.is_empty() => return Ok(name),
            Some('"') => return Err("a quoted name is empty".into()),
            Some('\\') => match chars.next() {
                Some(c @ ('"' | '\\')) => name.push(c),
                _ => return Err("in a quoted name only `\\\"` and `\\\\` escape".into()),
            },
            Some(c) if c.is_control() => return Err("a control character in a quoted name".into()),
            Some(c) => name.push(c),
        }
    }
}

const KEYWORDS: [&str; 7] = ["IF", "THEN", "IS", "NOT", "AND", "OR", "WITH"];

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek_is(&self, keyword: &str) -> bool {
        (self.tokens.get(self.at))
            .is_some_and(|(t, quoted)| !quoted && t.eq_ignore_ascii_case(keyword))
    }

    fn take(&mut self, keyword: &str) -> bool {
        let found = self.peek_is(keyword);
        self.at += usize::from(found);
        found
    }

    fn keyword(&mut self, keyword: &str) -> Result<(), String> {
        if self.take(keyword) {
            return Ok(());
        }
        let found = self
            .tokens
            .get(self.at)
            .map_or("the end", |(t, _)| t.as_str());
        Err(format!("expected {keyword}, found '{found}'"))
    }

    fn name(&mut self, what: &str) -> Result<String, String> {
        let (token, quoted) = self.tokens.get(self.at).ok_or(format!("expected {what}"))?;
        let reserved = KEYWORDS.iter().any(|k| token.eq_ignore_ascii_case(k));
        if !quoted && (reserved || token == "(" || token == ")") {
            return Err(format!("expected {what}, found '{token}'"));
        }
        self.at += 1;
        Ok(token.clone())
    }

    /// `out IS term [WITH weight]`.
    fn consequent(&mut self) -> Result<(String, String, Option<f64>), String> {
        let var = self.name("an output variable")?;
        self.keyword("IS")?;
        let term = self.name("a term")?;
        if !self.take("WITH") {
            return Ok((var, term, None));
        }
        let w = self.name("a weight")?;
        let parsed = w.parse::<f64>().ok().filter(|w| w.is_finite() && *w >= 0.0);
        let weight = parsed.ok_or_else(|| format!("weight '{w}' is not a number ≥ 0"))?;
        Ok((var, term, Some(weight)))
    }

    fn or(&mut self) -> Result<Cond, String> {
        let mut left = self.and()?;
        while self.take("OR") {
            left = Cond::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Cond, String> {
        let mut left = self.unary()?;
        while self.take("AND") {
            left = Cond::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Cond, String> {
        if self.take("NOT") {
            return Ok(Cond::Not(Box::new(self.unary()?)));
        }
        if self
            .tokens
            .get(self.at)
            .is_some_and(|(t, q)| !q && t == "(")
        {
            self.at += 1;
            let inner = self.or()?;
            return match self.tokens.get(self.at) {
                Some((t, false)) if t == ")" => {
                    self.at += 1;
                    Ok(inner)
                }
                _ => Err("expected ')'".into()),
            };
        }
        let var = self.name("an input variable")?;
        self.keyword("IS")?;
        let not = self.take("NOT");
        let term = self.name("a term")?;
        Ok(Cond::Is { var, term, not })
    }
}
