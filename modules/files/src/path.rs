//! Where a file goes below the base of its datasource. Every path is
//! relative and made of plain segments, so nothing (data included) can
//! reach outside the base: no `..`, no `.`, no empty segment (an absolute
//! path starts with one), no leading dot (the writer's temporary names),
//! and only `A–Z a–z 0–9 . _ - =` in a segment.

use std::fmt::Write;

use jiff::Timestamp;
use jiff::tz::TimeZone;

const MAX_SEGMENT: usize = 200;
const MAX_PATH: usize = 1024;

/// Checks `path` as a relative path below the base; `what` names it in errors.
pub fn relative(path: &str, what: &str) -> Result<(), String> {
    if path.len() > MAX_PATH {
        return Err(format!("{what}: longer than {MAX_PATH} bytes"));
    }
    for segment in path.split('/') {
        segment_ok(segment).map_err(|why| format!("{what} '{path}': {why}"))?;
    }
    Ok(())
}

fn segment_ok(segment: &str) -> Result<(), &'static str> {
    if segment.is_empty() {
        return Err("empty segment or absolute path");
    }
    if segment.starts_with('.') {
        return Err("a segment may not start with '.' (no '..', no hidden names)");
    }
    if segment.len() > MAX_SEGMENT {
        return Err("segment longer than 200 bytes");
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '=');
    if !segment.chars().all(plain) {
        return Err("only A-Z a-z 0-9 . _ - = are allowed in a segment");
    }
    Ok(())
}

/// One piece of a file name template.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Unique,
}

/// `name` of `file_write`, e.g. `{yyyy}/{MM}/{dd}/events-{HH}{mm}-{unique}.jsonl`.
/// Times are UTC; `{unique}` must be in the file name, so two writers (pods,
/// revisions, steps) never pick the same name.
#[derive(Debug, Clone)]
pub struct NameTemplate(Vec<Piece>);

impl NameTemplate {
    pub fn parse(template: &str) -> Result<Self, String> {
        let pieces = pieces(template)?;
        let last_slash = template.rfind('/').map_or(0, |i| i + 1);
        if !template[last_slash..].contains("{unique}") {
            return Err(format!(
                "name '{template}': the file name needs {{unique}}, so writers never collide"
            ));
        }
        let parsed = Self(pieces);
        // A sample shows the static parts are plain segments.
        relative(&parsed.render(0, "0-1"), "name")?;
        Ok(parsed)
    }

    /// The relative path for a file opened at `millis` (UTC) with `unique`.
    pub fn render(&self, millis: i64, unique: &str) -> String {
        let time = Timestamp::from_millisecond(millis)
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .to_zoned(TimeZone::UTC);
        let mut out = String::new();
        for piece in &self.0 {
            // Writing into a String cannot fail.
            let _ = match piece {
                Piece::Text(text) => write!(out, "{text}"),
                Piece::Year => write!(out, "{:04}", time.year()),
                Piece::Month => write!(out, "{:02}", time.month()),
                Piece::Day => write!(out, "{:02}", time.day()),
                Piece::Hour => write!(out, "{:02}", time.hour()),
                Piece::Minute => write!(out, "{:02}", time.minute()),
                Piece::Second => write!(out, "{:02}", time.second()),
                Piece::Unique => write!(out, "{unique}"),
            };
        }
        out
    }
}

fn pieces(template: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            pieces.push(Piece::Text(rest[..open].to_owned()));
        }
        let close = (rest[open..].find('}'))
            .ok_or_else(|| format!("name '{template}': '{{' without '}}'"))?;
        pieces.push(placeholder(&rest[open + 1..open + close], template)?);
        rest = &rest[open + close + 1..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Text(rest.to_owned()));
    }
    Ok(pieces)
}

fn placeholder(name: &str, template: &str) -> Result<Piece, String> {
    Ok(match name {
        "yyyy" => Piece::Year,
        "MM" => Piece::Month,
        "dd" => Piece::Day,
        "HH" => Piece::Hour,
        "mm" => Piece::Minute,
        "ss" => Piece::Second,
        "unique" => Piece::Unique,
        other => {
            return Err(format!(
                "name '{template}': unknown placeholder {{{other}}} \
                 (yyyy, MM, dd, HH, mm, ss, unique)"
            ));
        }
    })
}

/// The temporary name of a file being written, next to its final name.
pub fn temporary(relative: &str) -> String {
    match relative.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/.{file}.tmp"),
        None => format!(".{relative}.tmp"),
    }
}

/// The files below `dir` with their path relative to `base` (`/`-separated),
/// as `relative` accepts it; anything else (a stray or hidden file) is left.
pub fn walk(
    base: &std::path::Path,
    dir: &std::path::Path,
    found: &mut Vec<(std::path::PathBuf, String)>,
) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(base, &path, found);
            continue;
        }
        let Ok(inner) = path.strip_prefix(base) else {
            continue;
        };
        let parts: Option<Vec<&str>> = inner.components().map(|c| c.as_os_str().to_str()).collect();
        let Some(parts) = parts else { continue };
        let relative = parts.join("/");
        if self::relative(&relative, "staging").is_ok() {
            found.push((path, relative));
        }
    }
}
