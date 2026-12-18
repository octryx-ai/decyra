//! `decyra graph [<solution or project>] [--server s] [--stream name]
//! [--format mermaid|dot|json|markdown] [--focus <resource|step|field>]
//! [--timing <trace answers>]`: the folder defaults to `DECYRA_BUNDLE`; a
//! project needs `--server` when it has more than one; without `--stream`
//! every pipeline.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use super::{build, render, timings};

#[derive(Default)]
struct Options {
    dir: Option<String>,
    server: Option<String>,
    stream: Option<String>,
    format: Option<String>,
    focus: Option<String>,
    timing: Option<String>,
}

fn options(args: &[String]) -> Result<Options> {
    let mut o = Options {
        dir: std::env::var("DECYRA_BUNDLE").ok(),
        ..Options::default()
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let slot = match arg.as_str() {
            "--server" => &mut o.server,
            "--stream" => &mut o.stream,
            "--format" => &mut o.format,
            "--focus" => &mut o.focus,
            "--timing" => &mut o.timing,
            flag if flag.starts_with("--") => bail!("decyra graph: unknown option {flag}"),
            path => {
                o.dir = Some(path.to_owned());
                continue;
            }
        };
        *slot = Some(
            rest.next()
                .cloned()
                .with_context(|| format!("{arg} needs a value"))?,
        );
    }
    Ok(o)
}

pub fn command(args: &[String]) -> Result<()> {
    let o = options(args)?;
    let dir = PathBuf::from(o.dir.context("decyra graph <folder> (or DECYRA_BUNDLE)")?);
    let dir = server_dir(&dir, o.server.as_deref())?;
    let compiled = crate::authoring::compile(&dir)?;
    let root = compiled.as_ref().map_or(dir.as_path(), |c| c.dir());
    let (bundle, _) = decyra_model::load_dir_partly(root).map_err(anyhow::Error::from)?;
    let timings = (o.timing.as_deref())
        .map(|path| {
            timings(&std::fs::read_to_string(path).with_context(|| format!("read {path}"))?)
        })
        .transpose()?;
    let pipelines: Vec<String> = match &o.stream {
        Some(name) => {
            let found = (bundle
                .entrypoints
                .get(name)
                .map(|e| e.spec.pipeline_ref.clone()))
            .or_else(|| bundle.pipelines.contains_key(name).then(|| name.clone()));
            vec![found.with_context(|| format!("no stream '{name}'"))?]
        }
        None => bundle.pipelines.keys().cloned().collect(),
    };
    let script = |s: &str| bundle.script_source(s).map(str::to_owned);
    let format = o.format.as_deref().unwrap_or("markdown");
    let mut out = Vec::new();
    for name in &pipelines {
        let graph = build(name, &bundle.pipelines[name].spec, &script);
        out.push(render(
            &graph,
            format,
            timings.as_ref(),
            o.focus.as_deref(),
        )?);
    }
    println!("{}", out.join("\n"));
    Ok(())
}

/// The folder of `server` in a project (`servers/<name>/server.yaml`),
/// the folder itself otherwise.
fn server_dir(dir: &Path, server: Option<&str>) -> Result<PathBuf> {
    if decyra_authoring::is_authoring(dir) || !dir.join("servers").is_dir() {
        return Ok(dir.to_path_buf());
    }
    let mut names: Vec<String> = (std::fs::read_dir(dir.join("servers"))?.flatten())
        .filter(|e| e.path().join(decyra_authoring::SERVER_FILE).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let chosen = match server {
        Some(name) => names.iter().find(|n| *n == name),
        None if names.len() == 1 => names.first(),
        None => bail!("a project of several servers: --server {}", names.join("|")),
    };
    let chosen = chosen.ok_or_else(|| {
        anyhow!(
            "no server '{}' ({})",
            server.unwrap_or_default(),
            names.join(", ")
        )
    })?;
    Ok(dir.join("servers").join(chosen))
}
