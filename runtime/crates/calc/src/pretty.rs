//! A long formula over lines as people read it (`decyra fmt`): a call that
//! does not fit the width puts its arguments on their own lines, indented
//! by two; short arguments share lines; `LET` keeps each name with its value,
//! `RECORD` each key with its value, `LAMBDA` its parameters on the first
//! line. Only whitespace outside texts changes (checked); `one_line` undoes
//! it, so formatting twice gives the same lines.

mod readable;

/// The lines of `formula` (any layout) within `width` characters, or `None`
/// when it is no call or would not stay the same formula.
pub fn pretty(formula: &str, width: usize) -> Option<Vec<String>> {
    let one = one_line(formula);
    if parse_call(&one).is_none() {
        return readable::lines(&one, width);
    }
    let mut lines = lay(&one, 0, width, true);
    if lines.len() > MAX_LINES - 30 {
        lines = lay(&one, 0, width, false);
    }
    let same = squeeze(&lines.join("\n")) == squeeze(&one);
    (same && lines.len() <= MAX_LINES - 20).then_some(lines)
}

/// The formula on one line: a line break with its indentation goes away
/// after `(` and before `)`, else it is one space. Texts stay as they are.
pub fn one_line(formula: &str) -> String {
    let chars: Vec<char> = formula.trim().chars().collect();
    let (mut out, mut text, mut i) = (String::new(), false, 0);
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            text = !text;
        }
        if !text && c.is_whitespace() {
            let start = i;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            if !run.contains('\n') {
                out.push_str(&run);
            } else if !(out.ends_with('(') || chars.get(i) == Some(&')')) {
                out.push(' ');
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Lines a formula may take before it is left on fewer, wider ones.
const MAX_LINES: usize = 480;

fn len(s: &str) -> usize {
    s.chars().count()
}

/// The formula without whitespace outside texts.
fn squeeze(s: &str) -> String {
    let mut text = false;
    s.chars()
        .filter(|c| {
            if *c == '"' {
                text = !text;
            }
            text || *c == '"' || !c.is_whitespace()
        })
        .collect()
}

/// The arguments at the top level of `s`, split at commas.
fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth, mut text) = (Vec::new(), String::new(), 0i32, false);
    for c in s.chars() {
        match c {
            '"' => text = !text,
            '(' if !text => depth += 1,
            ')' if !text => depth -= 1,
            ',' if !text && depth == 0 => {
                out.push(cur.trim().to_owned());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur.trim().to_owned());
    }
    out
}

/// `NAME(args)` when `s` is one call, its `)` the last character.
fn parse_call(s: &str) -> Option<(String, Vec<String>)> {
    let open = s.find('(')?;
    let name = &s[..open];
    let ident = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ident || !s.ends_with(')') {
        return None;
    }
    let (mut depth, mut text) = (0i32, false);
    for (i, c) in s.char_indices().skip(open) {
        match c {
            '"' => text = !text,
            '(' if !text => depth += 1,
            ')' if !text => {
                depth -= 1;
                if depth == 0 {
                    return (i == s.len() - 1)
                        .then(|| (name.to_owned(), split_args(&s[open + 1..i])));
                }
            }
            _ => {}
        }
    }
    None
}

/// Items joined by ", ", a new line when the next does not fit.
fn wrap(items: &[String], pad: &str, width: usize) -> Vec<String> {
    let (mut lines, mut cur) = (Vec::new(), pad.to_owned());
    for (i, item) in items.iter().enumerate() {
        let piece = if i + 1 < items.len() {
            format!("{item}, ")
        } else {
            item.clone()
        };
        if cur != pad && len(&cur) + len(&piece) > width {
            lines.push(cur.trim_end().to_owned());
            cur = format!("{pad}{piece}");
        } else {
            cur.push_str(&piece);
        }
    }
    if !cur.trim().is_empty() {
        lines.push(cur.trim_end().to_owned());
    }
    lines
}

/// Each argument laid out below the call, all but the last with a comma.
fn each(args: &[String], ind: usize, width: usize, extra: bool, out: &mut Vec<String>) {
    for (i, a) in args.iter().enumerate() {
        let mut sub = lay(a, ind + 1, width, extra);
        if i + 1 < args.len()
            && let Some(last) = sub.last_mut()
        {
            last.push(',');
        }
        out.extend(sub);
    }
}

/// `key, value` on one line when it fits, else the value laid out after it.
fn pair(
    k: &str,
    v: &str,
    trail: &str,
    ind: usize,
    width: usize,
    extra: bool,
    out: &mut Vec<String>,
) {
    let inner = "  ".repeat(ind + 1);
    let one = format!("{inner}{k}, {v}{trail}");
    if len(&one) <= width {
        out.push(one);
    } else {
        let mut sub = lay(v, ind + 1, width, extra);
        sub[0] = format!("{inner}{k}, {}", sub[0].trim_start());
        if let Some(last) = sub.last_mut() {
            last.push_str(trail);
        }
        out.extend(sub);
    }
}

fn lay(s: &str, ind: usize, width: usize, extra: bool) -> Vec<String> {
    let pad = "  ".repeat(ind);
    if len(&pad) + len(s) <= width {
        return vec![format!("{pad}{s}")];
    }
    let Some((name, args)) = parse_call(s) else {
        let parts = split_args(s);
        return if parts.len() > 1 {
            wrap(&parts, &pad, width)
        } else {
            vec![format!("{pad}{s}")]
        };
    };
    match call(s, &name, &args, ind, width, extra) {
        Some(mut out) => {
            out.push(format!("{pad})"));
            out
        }
        None => vec![format!("{pad}{s}")],
    }
}

/// The lines of call `name(args)` up to its closing line; `None`: one line.
fn call(
    s: &str,
    name: &str,
    args: &[String],
    ind: usize,
    width: usize,
    extra: bool,
) -> Option<Vec<String>> {
    let pad = "  ".repeat(ind);
    let n = args.len();
    let mut out = Vec::new();
    let nested = ["REDUCE(", "LET(", "RECORD("].iter().any(|x| s.contains(x));
    match name {
        "REDUCE" | "IF" if n == 3 && (name == "REDUCE" || extra || nested) => {
            out.push(format!("{pad}{name}("));
            each(args, ind, width, extra, &mut out);
        }
        "LAMBDA" if n >= 2 => {
            out.push(format!("{pad}LAMBDA({},", args[..n - 1].join(", ")));
            out.extend(lay(&args[n - 1], ind + 1, width, extra));
        }
        "BLOCK" if n >= 2 => {
            out.push(format!("{pad}BLOCK({},", args[0]));
            each(&args[1..], ind, width, extra, &mut out);
        }
        "LET" if n >= 3 && n % 2 == 1 => {
            out.push(format!("{pad}LET("));
            for kv in args[..n - 1].chunks(2) {
                pair(&kv[0], &kv[1], ",", ind, width, extra, &mut out);
            }
            out.extend(lay(&args[n - 1], ind + 1, width, extra));
        }
        "RECORD" if n >= 2 && n.is_multiple_of(2) => {
            out.push(format!("{pad}RECORD("));
            record(args, ind, width, extra, &mut out);
        }
        _ if extra && n >= 1 => {
            out.push(format!("{pad}{name}("));
            if args.iter().all(|a| len(a) <= 60 && !a.contains('(')) {
                out.extend(wrap(args, &"  ".repeat(ind + 1), width));
            } else {
                each(args, ind, width, extra, &mut out);
            }
        }
        _ => return None,
    }
    Some(out)
}

/// A record's key-value pairs: several per line when all are simple, else
/// one per line.
fn record(args: &[String], ind: usize, width: usize, extra: bool, out: &mut Vec<String>) {
    let pairs: Vec<(&String, &String)> = args.chunks(2).map(|kv| (&kv[0], &kv[1])).collect();
    let complex = pairs.iter().any(|(_, v)| {
        len(v) > 85
            || ["REDUCE(", "LET(", "RECORD(", "BLOCK("]
                .iter()
                .any(|x| v.contains(x))
    });
    if complex {
        for (i, (k, v)) in pairs.iter().enumerate() {
            let trail = if i + 1 < pairs.len() { "," } else { "" };
            pair(k, v, trail, ind, width, extra, out);
        }
    } else {
        let items: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}, {v}")).collect();
        out.extend(wrap(&items, &"  ".repeat(ind + 1), width));
    }
}
