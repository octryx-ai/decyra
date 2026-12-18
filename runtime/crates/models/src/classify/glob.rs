//! Wildcard patterns: `*` any run of characters, `?` (in `glob` mode)
//! exactly one. The common forms (`a*`, `*a`, `*a*`) are plain prefix,
//! suffix and substring tests; others run a backtracking matcher on the
//! bytes that moves by whole characters, so it allocates nothing.

/// A compiled pattern.
#[derive(Debug, Clone)]
pub enum Pattern {
    Prefix(Box<str>),
    Suffix(Box<str>),
    Contains(Box<str>),
    General { pattern: Box<str>, question: bool },
}

impl Pattern {
    /// The pattern of `text`; `question` makes `?` a wildcard.
    pub fn new(text: &str, question: bool) -> Self {
        let plain = |s: &str| !(s.contains('*') || question && s.contains('?'));
        let inner = text.strip_prefix('*').and_then(|t| t.strip_suffix('*'));
        if let Some(mid) = inner.filter(|m| plain(m)) {
            return Self::Contains(mid.into());
        }
        if let Some(head) = text.strip_suffix('*').filter(|h| plain(h)) {
            return Self::Prefix(head.into());
        }
        if let Some(tail) = text.strip_prefix('*').filter(|t| plain(t)) {
            return Self::Suffix(tail.into());
        }
        Self::General {
            pattern: text.into(),
            question,
        }
    }

    pub fn matches(&self, text: &str) -> bool {
        match self {
            Self::Prefix(p) => text.starts_with(&**p),
            Self::Suffix(s) => text.ends_with(&**s),
            Self::Contains(m) => text.contains(&**m),
            Self::General { pattern, question } => {
                general(pattern.as_bytes(), text.as_bytes(), *question)
            }
        }
    }
}

/// The length of the UTF-8 character starting with `lead`.
fn char_len(lead: u8) -> usize {
    match lead {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}

/// Wildcards are ASCII and never part of a multi-byte character, and a
/// literal only matches whole characters, so a restart after `*` always
/// lies on a character boundary.
fn general(p: &[u8], t: &[u8], question: bool) -> bool {
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        match p.get(pi) {
            Some(b'*') => {
                star = Some((pi, ti));
                pi += 1;
            }
            Some(b'?') if question => {
                pi += 1;
                ti += char_len(t[ti]);
            }
            Some(&c) if c == t[ti] => {
                pi += 1;
                ti += 1;
            }
            _ => {
                let Some((sp, st)) = star else { return false };
                let next = st + char_len(t[st]);
                star = Some((sp, next));
                pi = sp + 1;
                ti = next;
            }
        }
    }
    p[pi.min(p.len())..].iter().all(|&c| c == b'*')
}
