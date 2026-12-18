pub fn repr(x: f64) -> String {
    if !x.is_finite() || x == 0.0 {
        return special(x, "0.0");
    }
    let (digits, exp) = shortest(x.abs());
    let mut out = String::with_capacity(digits.len() + 8);
    if x < 0.0 {
        out.push('-');
    }
    if (-4..16).contains(&exp) {
        push_fixed(&mut out, &digits, exp);
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        push_exponent(&mut out, exp);
    }
    out
}

/// `nan`, `inf` and `-inf`, or `zero` with the sign of a zero.
pub(crate) fn special(x: f64, zero: &str) -> String {
    let sign = if x.is_sign_negative() && !x.is_nan() {
        "-"
    } else {
        ""
    };
    match x {
        _ if x.is_nan() => "nan".into(),
        _ if x.is_infinite() => format!("{sign}inf"),
        _ => format!("{sign}{zero}"),
    }
}

// Round ties to even when both candidates round-trip.
fn shortest(x: f64) -> (String, i32) {
    let (digits, _) = digits(&format!("{x:e}"));
    let rounded = format!("{:.*e}", digits.len() - 1, x);
    if rounded
        .parse::<f64>()
        .is_ok_and(|back| back.to_bits() == x.to_bits())
    {
        self::digits(&rounded)
    } else {
        self::digits(&format!("{x:e}"))
    }
}

/// The digits (without point) and decimal exponent of Rust's `{:e}` text of
/// a non-negative number, e.g. `1.25e-3` → (`125`, -3).
pub(crate) fn digits(text: &str) -> (String, i32) {
    let (mantissa, exp) = text.split_once('e').unwrap_or((text, "0"));
    let digits = mantissa.chars().filter(char::is_ascii_digit).collect();
    (digits, exp.parse().unwrap_or(0))
}

/// `digits` × 10^(exp + 1 - len) in fixed notation, at least `.0`.
fn push_fixed(out: &mut String, digits: &str, exp: i32) {
    let zeros = |out: &mut String, n: usize| out.extend(std::iter::repeat_n('0', n));
    match usize::try_from(exp + 1) {
        Err(_) | Ok(0) => {
            out.push_str("0.");
            zeros(out, usize::try_from(-exp - 1).unwrap_or(0));
            out.push_str(digits);
        }
        Ok(point) if point >= digits.len() => {
            out.push_str(digits);
            zeros(out, point - digits.len());
            out.push_str(".0");
        }
        Ok(point) => {
            out.push_str(&digits[..point]);
            out.push('.');
            out.push_str(&digits[point..]);
        }
    }
}

/// Python's exponent: `e`, sign and at least two digits.
pub(crate) fn push_exponent(out: &mut String, exp: i32) {
    use std::fmt::Write as _;
    out.push('e');
    out.push(if exp < 0 { '-' } else { '+' });
    let _ = write!(out, "{:02}", exp.unsigned_abs());
}
