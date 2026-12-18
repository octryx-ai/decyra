//! `decyra lists impact`: the requests of a file (JSON lines, synthetic or
//! recorded) run as a simulation of the bundle twice, with the lists it
//! has and with the new folder in place of a `lists` datasource's `dir`;
//! the hits of every `list_match` step are counted per list and tenant and
//! per entry, before and after. Nothing is written or sent.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use decyra_model::Bundle;
use serde_json::{Value, json};

use super::Outcome;
use crate::runtime::Runtime;

#[derive(Default)]
struct Flags {
    requests: Option<String>,
    pipeline: Option<String>,
    entrypoint: Option<String>,
    datasource: Option<String>,
}

/// Hits per (list, tenant) and per (list, entry): before, after.
type Counts = BTreeMap<(String, String), (u64, u64)>;

pub(super) async fn run(rt: &Runtime, new: &Path, args: &[String]) -> Result<Outcome> {
    let flags = flags(args)?;
    let checked = super::read(new).and_then(|loaded| loaded.index().map(drop));
    checked.map_err(|e| anyhow!("{}: {e}", new.display()))?;
    let secrets = rt.secrets();
    let bundle = secrets.load(&rt.settings.bundle)?;
    let pipeline = target(
        &bundle,
        flags.pipeline.as_deref(),
        flags.entrypoint.as_deref(),
    )?;
    let changed = with_folder(&bundle, new, flags.datasource.as_deref())?;
    let file = flags
        .requests
        .as_deref()
        .context("--requests FILE is needed")?;
    let inputs = requests(Path::new(file), flags.entrypoint.as_deref())?;
    let simulate =
        |b| crate::simulate::simulate_bundle(b, &rt.registry, &secrets, &pipeline, &inputs);
    let (before, after) = (simulate(&bundle).await?, simulate(&changed).await?);
    let steps = list_steps(&bundle, &pipeline);
    let (mut lists, mut entries, mut moved) = (Counts::new(), Counts::new(), 0);
    for (old, new) in before.iter().zip(&after) {
        let (a, b) = (hits(old, &steps), hits(new, &steps));
        moved += usize::from(a != b);
        add(&mut lists, &mut entries, &a, false);
        add(&mut lists, &mut entries, &b, true);
    }
    let text = render(&lists, &entries, inputs.len(), moved);
    Ok(Outcome { text, passed: true })
}

fn flags(args: &[String]) -> Result<Flags> {
    let mut flags = Flags::default();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            bail!(super::USAGE)
        };
        let slot = match flag.as_str() {
            "--requests" => &mut flags.requests,
            "--pipeline" => &mut flags.pipeline,
            "--entrypoint" => &mut flags.entrypoint,
            "--datasource" => &mut flags.datasource,
            _ => bail!(super::USAGE),
        };
        *slot = Some(value.clone());
    }
    Ok(flags)
}

/// The pipeline named, or the one the entrypoint runs (shared with the
/// workbench's `lists-impact`).
pub(crate) fn target(
    bundle: &Bundle,
    pipeline: Option<&str>,
    entrypoint: Option<&str>,
) -> Result<String> {
    match (pipeline, entrypoint) {
        (Some(pipeline), None) => Ok(pipeline.to_owned()),
        (None, Some(name)) => (bundle.entrypoints.get(name))
            .map(|e| e.spec.pipeline_ref.clone())
            .ok_or_else(|| anyhow!("no entrypoint '{name}'")),
        _ => bail!("name either --pipeline or --entrypoint"),
    }
}

/// The ids of the `list_match` steps of `pipeline`.
pub(crate) fn list_steps<'a>(bundle: &'a Bundle, pipeline: &str) -> Vec<&'a str> {
    let nodes = bundle.pipelines.get(pipeline).map(|p| &p.spec.nodes);
    (nodes.into_iter().flatten())
        .filter(|n| n.kind == "list_match")
        .map(|n| n.id.as_str())
        .collect()
}

/// The bundle with `dir` of its `lists` datasource set to `folder`.
fn with_folder(bundle: &Bundle, folder: &Path, name: Option<&str>) -> Result<Bundle> {
    let mut changed = bundle.clone();
    let mut lists = (changed.datasources.iter_mut())
        .filter(|(n, d)| d.spec.kind == "lists" && name.is_none_or(|name| name == n.as_str()));
    let (Some((_, datasource)), None) = (lists.next(), lists.next()) else {
        bail!(
            "the bundle needs exactly one datasource of type lists (or name it with --datasource)"
        );
    };
    let folder = std::fs::canonicalize(folder).with_context(|| folder.display().to_string())?;
    let dir = folder.to_string_lossy().into_owned();
    datasource.spec.config.insert("dir".into(), json!(dir));
    Ok(changed)
}

/// One `{payload, meta}` per line; a line without `payload` is the
/// payload. With an entrypoint, `meta.entrypoint` names it, so its input
/// contract applies as in the simulation.
fn requests(path: &Path, entrypoint: Option<&str>) -> Result<Vec<Value>> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    lines
        .map(|(i, line)| {
            let value: Value = serde_json::from_str(line)
                .with_context(|| format!("{}:{}", path.display(), i + 1))?;
            let mut input = if value.get("payload").is_some() {
                value
            } else {
                json!({"payload": value})
            };
            entered(&mut input, entrypoint)
                .map_err(|e| anyhow!("{}:{}: {e}", path.display(), i + 1))?;
            Ok(input)
        })
        .collect()
}

/// Sets `meta.entrypoint` to `entrypoint` unless the input names one, so
/// that its input contract applies as in the simulation.
pub(crate) fn entered(input: &mut Value, entrypoint: Option<&str>) -> Result<()> {
    let meta = input.get("meta").filter(|m| !m.is_null());
    if meta.is_some_and(|m| !m.is_object()) {
        bail!("meta must be an object");
    }
    if let (Some(name), None) = (entrypoint, input.pointer("/meta/entrypoint")) {
        input["meta"]["entrypoint"] = json!(name);
    }
    Ok(())
}

/// The (list, tenant, entry) hits of one simulated request.
pub(crate) fn hits(sim: &Value, steps: &[&str]) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    for step in steps {
        let node = &sim["nodes"][*step];
        let tenant = node["tenant"].as_str().unwrap_or_default().to_owned();
        let checks = node["checks"]
            .as_object()
            .into_iter()
            .flat_map(|c| c.values());
        for entry in checks.flat_map(|c| c["entries"].as_array().into_iter().flatten()) {
            let text = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
            found.push((text("list"), tenant.clone(), text("id")));
        }
    }
    found.sort();
    found.dedup();
    found
}

fn add(lists: &mut Counts, entries: &mut Counts, hits: &[(String, String, String)], after: bool) {
    let mut seen = std::collections::BTreeSet::new();
    for (list, tenant, entry) in hits {
        let bump = |slot: &mut (u64, u64)| if after { slot.1 += 1 } else { slot.0 += 1 };
        if seen.insert((list, tenant)) {
            bump(lists.entry((list.clone(), tenant.clone())).or_default());
        }
        bump(entries.entry((list.clone(), entry.clone())).or_default());
    }
}

fn render(lists: &Counts, entries: &Counts, requests: usize, moved: usize) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "{requests} requests, {moved} with other hits");
    for ((list, tenant), (before, after)) in lists {
        let tenant = if tenant.is_empty() { "-" } else { tenant };
        let _ = writeln!(
            text,
            "list   {list}  tenant {tenant}  requests {before} -> {after}"
        );
    }
    for ((list, entry), (before, after)) in entries.iter().filter(|(_, (a, b))| a != b) {
        let entry = decyra_module_lists::check::shown(entry);
        let _ = writeln!(text, "entry  {list}  {entry}  hits {before} -> {after}");
    }
    text
}
