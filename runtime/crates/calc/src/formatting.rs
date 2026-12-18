//! Shared key matching, IP parsing and decimal formatting.
/// Four parts of 1 to 3 digits, each at most 255 (leading zeros accepted).
pub(crate) fn ipv4(t: &str) -> Option<u32> {
    let parts: Vec<&str> = t.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut n: u32 = 0;
    for p in parts {
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let v: u32 = p.parse().ok()?;
        if v > 255 {
            return None;
        }
        n = n * 256 + v;
    }
    Some(n)
}

/// Eight groups of 1 to 4 hex digits, `::` once for the missing ones, an
/// IPv4 address as the last two.
pub(crate) fn ipv6(t: &str) -> Option<u128> {
    let mut s = t.to_owned();
    let tail = v4_tail(&mut s)?;
    let parts: Vec<&str> = s.split("::").collect();
    if parts.len() > 2 {
        return None;
    }
    let split = |p: &str| {
        if p.is_empty() {
            Vec::new()
        } else {
            p.split(':').map(str::to_owned).collect()
        }
    };
    let left = split(parts[0]);
    let mut right = if parts.len() == 2 {
        split(parts[1])
    } else {
        Vec::new()
    };
    right.extend(tail);
    let fill = 8_i64 - i64::try_from(left.len() + right.len()).ok()?;
    if (parts.len() == 1 && fill != 0) || fill < 0 {
        return None;
    }
    let zeros = std::iter::repeat_n("0".to_owned(), usize::try_from(fill).ok()?);
    let mut n: u128 = 0;
    for g in left.into_iter().chain(zeros).chain(right) {
        if g.is_empty() || g.len() > 4 || !g.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        n = n * 65536 + u128::from(u16::from_str_radix(&g, 16).ok()?);
    }
    Some(n)
}

/// An IPv4 address at the end, as its two groups (hex), taken off `s`;
/// none without one; `None` when it is no address.
fn v4_tail(s: &mut String) -> Option<Vec<String>> {
    if !s.contains('.') {
        return Some(Vec::new());
    }
    let k = s.rfind(':')?;
    let v4 = ipv4(&s[k + 1..])?;
    s.truncate(k + 1);
    if s.ends_with(':') && !s.ends_with("::") {
        s.pop();
    }
    Some(vec![
        format!("{:x}", v4 / 65536),
        format!("{:x}", v4 % 65536),
    ])
}

/// `pattern` (`*` any characters, `?` one) matches all of `text`.
pub(crate) fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// `x` (not negative) times 10^n, rounded to a whole number from its exact
/// binary value; none from 10^30 on.
pub(crate) fn round_exact(x: f64, n: u32, even: bool) -> Option<u128> {
    const LIMIT: u128 = 10u128.pow(30);
    if x >= 1e30 {
        return None;
    }
    let bits = x.to_bits();
    let exp = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    let frac = u128::from(bits & ((1 << 52) - 1));
    let (mant, shift) = if exp == 0 {
        (frac, -1074)
    } else {
        (frac | 1 << 52, exp - 1075)
    };
    let scaled = mant.checked_mul(10u128.pow(n))?;
    let rounded = if shift >= 0 {
        scaled.checked_mul(1u128.checked_shl(shift.unsigned_abs())?)?
    } else {
        let k = shift.unsigned_abs();
        if k > 120 {
            0
        } else {
            let (whole, rest) = (scaled >> k, scaled & ((1 << k) - 1));
            let half = 1u128 << (k - 1);
            let up = rest > half || (rest == half && (!even || whole % 2 == 1));
            whole + u128::from(up)
        }
    };
    (rounded < LIMIT).then_some(rounded)
}

/// The decimal text of `scaled` / 10^n, trailing zeros removed; `-` only
/// when it is not zero.
pub(crate) fn write_scaled(scaled: u128, n: usize, negative: bool) -> String {
    let mut digits = scaled.to_string();
    while digits.len() <= n {
        digits.insert(0, '0');
    }
    let (whole, fraction) = digits.split_at(digits.len() - n);
    let fraction = fraction.trim_end_matches('0');
    let sign = if negative && scaled != 0 { "-" } else { "" };
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}
