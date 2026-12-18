/// How a number becomes a whole number when stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    /// Towards zero.
    Truncate,
    /// Half away from zero (`floor(x + 0.5)`, mirrored for negatives).
    HalfUp,
    /// Half to even.
    HalfEven,
}

impl Round {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "truncate" => Ok(Self::Truncate),
            "halfUp" => Ok(Self::HalfUp),
            "halfEven" => Ok(Self::HalfEven),
            _ => Err(format!(
                "round '{name}' is none of truncate, halfUp, halfEven"
            )),
        }
    }

    // Exact float comparison is the rule here.
    #[allow(clippy::float_cmp)]
    pub fn apply(self, x: f64) -> f64 {
        match self {
            Self::Truncate => x.trunc(),
            Self::HalfUp if x < 0.0 => -((-x + 0.5).floor()),
            Self::HalfUp => (x + 0.5).floor(),
            Self::HalfEven => {
                let f = x.floor();
                let d = x - f;
                if d > 0.5 || (d == 0.5 && f % 2.0 != 0.0) {
                    f + 1.0
                } else {
                    f
                }
            }
        }
    }
}

pub fn text_number(text: &str) -> f64 {
    let t = text.trim_matches([' ', '\t', '\r', '\n']);
    let Some(first) = t.chars().next() else {
        return 0.0;
    };
    if t.contains('_') || !"0123456789+-.".contains(first) {
        return 0.0;
    }
    let lower = t.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return 0.0;
    }
    t.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .unwrap_or(0.0)
}

#[allow(clippy::float_cmp)]
pub(crate) fn float_text(x: f64) -> String {
    if x == x.floor() && x.abs() < 1e15 {
        #[allow(clippy::cast_possible_truncation)]
        return (x as i64).to_string();
    }
    super::format::repr(x)
}

/// An optional `-` and digits only; too large is no position.
pub(crate) fn whole_text(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
