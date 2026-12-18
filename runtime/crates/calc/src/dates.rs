//! UTC date patterns shared by both evaluators.
use crate::arithmetic::civil_days;
mod parse;
pub(crate) use parse::parse_date;
type Res<T> = Result<T, String>;
fn fail<T>(message: &str) -> Res<T> {
    Err(format!("formula: {message}"))
}

/// One piece of a pattern.
#[derive(Clone, Debug)]
pub(super) enum Tok {
    Field(char, usize),
    Lit(String),
    Opt(Vec<Tok>),
}

const LETTERS: &str = "yuMdHmsSxX";

/// The pieces of `pattern`.
pub(super) fn tokens(pattern: &str, what: &str) -> Res<Vec<Tok>> {
    let chars: Vec<char> = pattern.chars().collect();
    let (toks, end) = until(&chars, 0, false, what)?;
    if end < chars.len() {
        return fail(&format!("{what}: `]` without `[` in the pattern"));
    }
    Ok(toks)
}

fn until(chars: &[char], mut i: usize, nested: bool, what: &str) -> Res<(Vec<Tok>, usize)> {
    let mut out = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        match c {
            ']' if nested => return Ok((out, i + 1)),
            ']' => return Ok((out, i)),
            '[' => {
                let (inner, next) = until(chars, i + 1, true, what)?;
                out.push(Tok::Opt(inner));
                i = next;
            }
            '\'' => {
                let (lit, next) = quoted(chars, i + 1);
                out.push(Tok::Lit(lit));
                i = next;
            }
            c if c.is_ascii_alphabetic() => {
                if !LETTERS.contains(c) {
                    return fail(&format!(
                        "{what}: '{c}' is no pattern letter (y, u, M, d, H, m, s, S, x, X)"
                    ));
                }
                let n = chars[i..].iter().take_while(|&&x| x == c).count();
                out.push(Tok::Field(if c == 'u' { 'y' } else { c }, n));
                i += n;
            }
            c => {
                out.push(Tok::Lit(c.to_string()));
                i += 1;
            }
        }
    }
    if nested {
        return fail(&format!("{what}: `[` without `]` in the pattern"));
    }
    Ok((out, i))
}

/// A quoted literal from `i` (after its opening quote): its text (`''` a
/// quote; `''` alone is one quote) and the index after its closing quote.
fn quoted(chars: &[char], mut i: usize) -> (String, usize) {
    let mut lit = String::new();
    while i < chars.len() {
        if chars[i] == '\'' && chars.get(i + 1) == Some(&'\'') {
            lit.push('\'');
            i += 2;
        } else if chars[i] == '\'' {
            break;
        } else {
            lit.push(chars[i]);
            i += 1;
        }
    }
    (if lit.is_empty() { "'".into() } else { lit }, i + 1)
}

/// The parts of a time: civil date, time of day, microseconds.
struct Parts {
    y: i64,
    mo: i64,
    d: i64,
    h: i64,
    mi: i64,
    s: i64,
    micros: i64,
}

fn pad(n: i64, width: usize) -> String {
    if n < 0 {
        format!("-{:0width$}", -n)
    } else {
        format!("{n:0width$}")
    }
}

fn write(toks: &[Tok], p: &Parts, out: &mut String) {
    for t in toks {
        match t {
            Tok::Lit(l) => out.push_str(l),
            Tok::Opt(inner) => write(inner, p, out),
            Tok::Field('y', 2) => out.push_str(&pad(p.y.rem_euclid(100), 2)),
            Tok::Field(c, n) => out.push_str(&match c {
                'y' => pad(p.y, *n),
                'M' => pad(p.mo, *n),
                'd' => pad(p.d, *n),
                'H' => pad(p.h, *n),
                'm' => pad(p.mi, *n),
                's' => pad(p.s, *n),
                'S' => format!("{:06}", p.micros)
                    .chars()
                    .chain(std::iter::repeat('0'))
                    .take(*n)
                    .collect(),
                'X' => "Z".into(),
                _ => ["+00", "+0000", "+00:00"][(*n).clamp(1, 3) - 1].into(),
            }),
        }
    }
}

/// `FORMAT_DATE(seconds, pattern)`: the time as text in `UTC`.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn format_date(time: Option<f64>, pattern: &str) -> Res<Option<String>> {
    let toks = tokens(pattern, "FORMAT_DATE")?;
    let Some(secs) = time else {
        return Ok(None);
    };
    if !secs.is_finite() || secs.abs() > 1e14 {
        return Ok(None);
    }
    let micros = (secs * 1e6).round() as i64;
    let whole = micros.div_euclid(1_000_000);
    let (y, mo, d) = civil_days(whole.div_euclid(86_400));
    let sod = whole.rem_euclid(86_400);
    let p = Parts {
        y,
        mo,
        d,
        h: sod / 3600,
        mi: sod % 3600 / 60,
        s: sod % 60,
        micros: micros.rem_euclid(1_000_000),
    };
    let mut out = String::new();
    write(&toks, &p, &mut out);
    Ok(Some(out))
}
