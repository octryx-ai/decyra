//! `decyra bundle compact <bundle> [--out DIR] [--threshold BYTES]
//! [--zstd LEVEL] [--ubjson]`: makes a bundle smaller without changing what
//! its nodes read. `--ubjson` saves the JSON boosters of model packages as
//! `XGBoost` UBJSON (`*.ubj`) and updates the packages and the package pins
//! in YAML (a pin is replaced as text, so the YAML keeps its layout). Then
//! every file larger than the threshold (default 1 MiB; YAML, pointers and
//! compressed files never) is stored as `<name>.zst`, which the loader
//! unpacks to `<name>`: references stay as they are. Runs before
//! `decyra artifacts push`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

const USAGE: &str = "usage: decyra bundle compact <bundle> [--out DIR] [--threshold BYTES] [--zstd LEVEL] [--ubjson]";

struct Compact {
    bundle: PathBuf,
    out: Option<PathBuf>,
    threshold: u64,
    level: i32,
    ubjson: bool,
}

pub fn bundle(args: &[String]) -> Result<()> {
    let compact = parse(args)?;
    let root = match &compact.out {
        Some(out) => {
            copy_tree(&compact.bundle, out)?;
            out.clone()
        }
        None => compact.bundle.clone(),
    };
    if compact.ubjson {
        ubjson(&root)?;
    }
    for (path, before, after) in compress(&root, compact.threshold, compact.level)? {
        println!("zstd     {path}  {before} → {after} bytes");
    }
    println!(
        "bundle {} digest {}",
        root.display(),
        decyra_model::digest_dir(&root)?
    );
    Ok(())
}

#[cfg(feature = "model")]
fn ubjson(root: &Path) -> Result<()> {
    crate::compact_ubjson::convert(root)
}

#[cfg(not(feature = "model"))]
fn ubjson(_: &Path) -> Result<()> {
    bail!("--ubjson needs the model module in this build")
}

fn parse(args: &[String]) -> Result<Compact> {
    let [command, bundle, rest @ ..] = args else {
        bail!(USAGE);
    };
    if command != "compact" {
        bail!(USAGE);
    }
    let mut compact = Compact {
        bundle: bundle.into(),
        out: None,
        threshold: 1 << 20,
        level: 19,
        ubjson: false,
    };
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        let mut value = || {
            rest.next()
                .with_context(|| format!("{flag}: value missing"))
        };
        match flag.as_str() {
            "--out" => compact.out = Some(value()?.into()),
            "--threshold" => compact.threshold = value()?.parse().context("--threshold")?,
            "--zstd" => compact.level = value()?.parse().context("--zstd")?,
            "--ubjson" => compact.ubjson = true,
            _ => bail!(USAGE),
        }
    }
    Ok(compact)
}

/// Files that may be stored compressed: above the threshold, not YAML, not
/// a pointer, not compressed already.
fn plain_files(root: &Path, threshold: u64) -> Result<Vec<(String, u64)>> {
    let files = decyra_model::file_sizes(root)?;
    Ok(files
        .into_iter()
        .filter(|(path, len)| {
            *len > threshold
                && *len >= decyra_model::pointer::MAX_POINTER_BYTES
                && !has_extension(path, &["yaml", "yml", "gz", "zst"])
        })
        .collect())
}

/// Whether `path` ends in one of `extensions` (any case).
pub(crate) fn has_extension(path: &str, extensions: &[&str]) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn compress(root: &Path, threshold: u64, level: i32) -> Result<Vec<(String, u64, u64)>> {
    let mut done = Vec::new();
    for (path, before) in plain_files(root, threshold)? {
        let from = root.join(&path);
        let bytes = std::fs::read(&from).with_context(|| path.clone())?;
        let packed = zstd::encode_all(&bytes[..], level).with_context(|| path.clone())?;
        let to = root.join(format!("{path}.zst"));
        if to.exists() {
            bail!("{path}.zst exists already");
        }
        std::fs::write(&to, &packed).with_context(|| format!("{path}.zst"))?;
        std::fs::remove_file(&from).with_context(|| path.clone())?;
        done.push((path, before, packed.len() as u64));
    }
    Ok(done)
}

/// Copies the bundle's files (dot entries as the loader skips them) into
/// an empty or new folder.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if std::fs::read_dir(to).is_ok_and(|mut entries| entries.next().is_some()) {
        bail!("{}: the target folder must be empty", to.display());
    }
    let files: BTreeMap<String, u64> = decyra_model::file_sizes(from)?.into_iter().collect();
    for path in files.keys() {
        let target = to.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from.join(path), &target).with_context(|| path.clone())?;
    }
    Ok(())
}
