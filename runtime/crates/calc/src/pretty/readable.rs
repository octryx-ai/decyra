//! Split only at top-level words. Token equality protects strings, field
//! names and the distinction between a single identifier and two words.
use crate::lexer::{Tok, tokens};

pub(super) fn lines(one: &str, width: usize) -> Option<Vec<String>> {
    let original = tokens(one).ok()?;
    let chars: Vec<_> = one.chars().collect();
    let mut lines = split(&original, &chars)?;
    crate::parser::parse(one).ok()?;
    if chars.len() <= width {
        return Some(vec![one.to_owned()]);
    }
    for line in lines.iter_mut().skip(1) {
        line.insert_str(0, "  ");
    }
    let formatted = tokens(&lines.join("\n")).ok()?;
    (lines.len() <= super::MAX_LINES - 20
        && original
            .iter()
            .map(|t| &t.tok)
            .eq(formatted.iter().map(|t| &t.tok)))
    .then_some(lines)
}

fn split(original: &[crate::lexer::Token], chars: &[char]) -> Option<Vec<String>> {
    let mut depth = 0;
    let mut start = 0;
    let mut lines = Vec::new();
    let conditional = matches!(&original.first()?.tok,Tok::Name(s) if s.eq_ignore_ascii_case("if"));
    for token in original {
        match &token.tok {
            Tok::Open => depth += 1,
            Tok::Close => depth -= 1,
            Tok::Name(word) if depth == 0 => {
                let at = token.col - 1;
                if at == 0 {
                    continue;
                }
                if !chars[at - 1].is_whitespace() {
                    continue;
                }
                let name = word.to_ascii_lowercase();
                if matches!(name.as_str(), "and" | "or")
                    || conditional && matches!(name.as_str(), "then" | "else")
                {
                    lines.push(
                        chars[start..at]
                            .iter()
                            .collect::<String>()
                            .trim_end()
                            .to_owned(),
                    );
                    start = at;
                }
            }
            _ => {}
        }
    }
    if lines.is_empty() {
        return None;
    }

    lines.push(chars[start..].iter().collect());
    Some(lines)
}
