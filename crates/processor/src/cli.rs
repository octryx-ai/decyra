//! `decyra artifacts push <bundle> [--threshold BYTES] [--out DIR]`: moves
//! the files of a bundle larger than the threshold (default 1 MiB, YAML
//! excepted) into the artifact store of `DECYRA_ARTIFACTS` and puts
//! pointers in their place, in the bundle or in a copy at `--out`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

const USAGE: &str = "usage: decyra artifacts push <bundle> [--threshold BYTES] [--out DIR]";
const DEFAULT_THRESHOLD: u64 = 1 << 20;

struct Push {
    bundle: PathBuf,
    threshold: u64,
    out: Option<PathBuf>,
}

pub async fn artifacts(args: &[String]) -> Result<()> {
    let push = parse(args)?;
    let settings = crate::settings::artifacts_from_env()?;
    let store = settings
        .store
        .context("DECYRA_ARTIFACTS must name the store")?;
    let store = decyra_artifacts::Store::open(&store)
        .await
        .map_err(anyhow::Error::msg)?;
    let out = push.out.as_deref();
    let converted = decyra_artifacts::push::push(&store, &push.bundle, push.threshold, out)
        .await
        .map_err(anyhow::Error::msg)?;
    for file in &converted {
        let state = if file.uploaded { "pushed " } else { "present" };
        let (size, sha) = (file.pointer.size, &file.pointer.sha256);
        println!("{state}  {}  {size} bytes  sha256:{sha}", file.path);
    }
    let result = push.out.unwrap_or(push.bundle);
    let digest = decyra_model::digest_dir(&result)?;
    let uploaded = converted.iter().filter(|f| f.uploaded).count();
    println!(
        "{} files moved behind pointers, {uploaded} uploaded; bundle {} digest {digest}",
        converted.len(),
        result.display()
    );
    Ok(())
}

fn parse(args: &[String]) -> Result<Push> {
    let [command, bundle, rest @ ..] = args else {
        bail!(USAGE);
    };
    if command != "push" {
        bail!(USAGE);
    }
    let mut push = Push {
        bundle: bundle.into(),
        threshold: DEFAULT_THRESHOLD,
        out: None,
    };
    for pair in rest.chunks(2) {
        match pair {
            [flag, value] if flag == "--threshold" => {
                push.threshold = value.parse().context("--threshold: bytes")?;
            }
            [flag, value] if flag == "--out" => push.out = Some(value.into()),
            _ => bail!(USAGE),
        }
    }
    Ok(push)
}
