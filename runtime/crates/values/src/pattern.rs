//! A regular expression for the regex functions of formulas and scripts:
//! the `regex` crate's engine (linear time) for every pattern it takes;
//! only a pattern it refuses, such as one with look-around (`(?<!\\)`,
//! `(?=…)`) or a back-reference, is compiled by `fancy-regex` instead,
//! which runs those parts by backtracking (bounded: past one million
//! steps the call fails instead of running on).

pub enum Pattern {
    Plain(regex::Regex),
    Fancy(Box<fancy_regex::Regex>),
}

impl Pattern {
    /// The pattern; the `regex` error when neither engine takes it.
    pub fn new(pattern: &str) -> Result<Self, String> {
        match regex::Regex::new(pattern) {
            Ok(plain) => Ok(Self::Plain(plain)),
            Err(refused) => fancy_regex::Regex::new(pattern)
                .map(|fancy| Self::Fancy(Box::new(fancy)))
                .map_err(|_| refused.to_string()),
        }
    }

    pub fn is_match(&self, text: &str) -> Result<bool, String> {
        match self {
            Self::Plain(re) => Ok(re.is_match(text)),
            Self::Fancy(re) => re.is_match(text).map_err(|e| e.to_string()),
        }
    }

    /// The first match.
    pub fn find(&self, text: &str) -> Result<Option<String>, String> {
        match self {
            Self::Plain(re) => Ok(re.find(text).map(|m| m.as_str().to_owned())),
            Self::Fancy(re) => (re.find(text))
                .map(|m| m.map(|m| m.as_str().to_owned()))
                .map_err(|e| e.to_string()),
        }
    }

    /// Group `group` of the first match (0: the whole match).
    pub fn group(&self, text: &str, group: usize) -> Result<Option<String>, String> {
        match self {
            Self::Plain(re) => Ok((re.captures(text))
                .and_then(|c| c.get(group))
                .map(|m| m.as_str().to_owned())),
            Self::Fancy(re) => (re.captures(text))
                .map(|c| c.and_then(|c| c.get(group)).map(|m| m.as_str().to_owned()))
                .map_err(|e| e.to_string()),
        }
    }

    /// Every match replaced; `$1` and `${name}` insert groups, `$$` is `$`.
    pub fn replace_all(&self, text: &str, with: &str) -> Result<String, String> {
        match self {
            Self::Plain(re) => Ok(re.replace_all(text, with).into_owned()),
            Self::Fancy(re) => (re.try_replacen(text, 0, with))
                .map(std::borrow::Cow::into_owned)
                .map_err(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pattern;

    #[test]
    fn look_around_and_back_references_work_plain_patterns_stay_plain() {
        let behind = Pattern::new(r"(?<!\\),").unwrap();
        assert!(matches!(behind, Pattern::Fancy(_)));
        assert_eq!(behind.replace_all(r"a,b\,c", ";").unwrap(), r"a;b\,c");
        let ahead = Pattern::new(r"\d+(?=EUR)").unwrap();
        assert_eq!(ahead.find("12USD 30EUR").unwrap().as_deref(), Some("30"));
        let not_ahead = Pattern::new(r"^(?!test)\w+$").unwrap();
        assert_eq!(
            (
                not_ahead.is_match("prod").unwrap(),
                not_ahead.is_match("test1").unwrap()
            ),
            (true, false)
        );
        let twice = Pattern::new(r"(\w)\1").unwrap();
        assert_eq!(twice.group("abccd", 1).unwrap().as_deref(), Some("c"));
        let plain = Pattern::new(r"^[A-Z]{2}-(\d{4})$").unwrap();
        assert!(matches!(plain, Pattern::Plain(_)));
        assert_eq!(plain.group("CH-8001", 1).unwrap().as_deref(), Some("8001"));
        let refused = Pattern::new("(unclosed").err().unwrap();
        assert!(refused.contains("unclosed"), "{refused}");
    }
}
