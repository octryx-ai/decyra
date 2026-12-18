//! `decyra lists`: tools for list folders of datasource `lists`, before a
//! change goes live. `check <folder|file>` finds errors and warnings,
//! `diff <old> <new>` names what changes per list and entry, `impact <new>
//! --requests FILE --pipeline NAME` counts the hits of requests on the
//! bundle's lists before and after (`docs/concepts/lists.md`).

pub(crate) mod impact;

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Result, bail};
use decyra_module_lists::check::{Severity, check};
use decyra_module_lists::diff::Kind::{Changed, Ended, Invalid, New, Removed};
use decyra_module_lists::diff::diff;
use decyra_module_lists::folder::Folder;
use decyra_module_lists::load::{Integrity, Loaded, load};

use crate::runtime::Runtime;

const USAGE: &str = "usage: decyra lists check <folder|file> [--keys FILE] | diff <old> <new> | \
    impact <folder> --requests FILE (--pipeline NAME | --entrypoint NAME) [--datasource NAME]";

/// What a tool found: the lines to print, and whether it passed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub text: String,
    pub passed: bool,
}

/// Runs `decyra lists <args>`; `impact` uses the bundle of `rt`.
pub async fn run(args: &[String], rt: &Runtime) -> Result<Outcome> {
    match args {
        [command, path] if command == "check" => Ok(check_folder(Path::new(path), None)),
        [command, path, flag, keys] if command == "check" && flag == "--keys" => {
            Ok(check_folder(Path::new(path), Some(Path::new(keys))))
        }
        [command, old, new] if command == "diff" => diff_folders(Path::new(old), Path::new(new)),
        [command, new, rest @ ..] if command == "impact" => {
            impact::run(rt, Path::new(new), rest).await
        }
        _ => bail!(USAGE),
    }
}

/// A folder or file read and checked for integrity (no pinned keys).
pub(crate) fn read(path: &Path) -> Result<Loaded, String> {
    load(&Folder::read(path)?, &Integrity::default())
}

/// The key rules of `--keys`: a YAML or JSON file shaped like a `lists`
/// datasource's `keys` (formats by key type, sensitive-key policy).
fn key_policy(file: &Path) -> Result<decyra_module_lists::policy::KeyPolicy, String> {
    let name = file.display();
    let text = std::fs::read_to_string(file).map_err(|e| format!("{name}: {e}"))?;
    let value = decyra_sdk::data_file::parse(&name.to_string(), &text)
        .map_err(|e| format!("{name}: {e}"))?;
    let policy: decyra_module_lists::policy::KeyPolicy =
        serde_json::from_value(value).map_err(|e| format!("{name}: {e}"))?;
    policy.checked().map_err(|e| format!("{name}: {e}"))
}

/// The folder read with the key rules of `keys`; on failure the place
/// (the rules file or the folder) and why.
fn read_with(path: &Path, keys: Option<&Path>) -> Result<Loaded, (String, String)> {
    let policy = keys.map(key_policy).transpose();
    let policy = policy.map_err(|e| (keys.unwrap_or(path).display().to_string(), e))?;
    let integrity = Integrity {
        keys: policy.unwrap_or_default(),
        ..Integrity::default()
    };
    (Folder::read(path).and_then(|folder| load(&folder, &integrity)))
        .map_err(|e| (path.display().to_string(), e))
}

fn check_folder(path: &Path, keys: Option<&Path>) -> Outcome {
    let loaded = match read_with(path, keys) {
        Ok(loaded) => loaded,
        Err((place, error)) => {
            return Outcome {
                text: format!("error  {place}  unreadable  {error}\n"),
                passed: false,
            };
        }
    };
    let findings = check(&loaded);
    let mut text = String::new();
    for f in &findings {
        let severity = if f.severity == Severity::Error {
            "error"
        } else {
            "warn "
        };
        let _ = writeln!(
            text,
            "{severity}  {}  {}  {}  {}",
            f.at, f.list, f.code, f.message
        );
    }
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let entries: usize = loaded.lists.iter().map(|l| l.rows.len()).sum();
    let warnings = findings.len() - errors;
    let lists = loaded.lists.len();
    let _ = writeln!(
        text,
        "{lists} lists, {entries} entries, {errors} errors, {warnings} warnings"
    );
    Outcome {
        text,
        passed: errors == 0,
    }
}

fn diff_folders(old: &Path, new: &Path) -> Result<Outcome> {
    let (before, after) = (
        read(old).map_err(anyhow::Error::msg)?,
        read(new).map_err(anyhow::Error::msg)?,
    );
    let changes = diff(&before, &after);
    let mut text = String::new();
    for c in &changes {
        let _ = writeln!(
            text,
            "{:<8} {}  {}  {}  {}",
            c.kind.name(),
            c.list,
            c.entry,
            c.at,
            c.detail
        );
    }
    let count = |kind| changes.iter().filter(|c| c.kind == kind).count();
    let _ = writeln!(
        text,
        "{} new, {} changed, {} ended, {} removed, {} invalid",
        count(New),
        count(Changed),
        count(Ended),
        count(Removed),
        count(Invalid)
    );
    Ok(Outcome {
        text,
        passed: count(Invalid) == 0,
    })
}
