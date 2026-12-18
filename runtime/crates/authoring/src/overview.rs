//! The solution at a glance: its streams with trigger and roles, the
//! library with "used by", stores, data, models and rule sets.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use decyra_model::Diagnostic;
use serde_json::{Map, Value, json};

use crate::compile::{Parsed, parse};
use crate::model::{Levels, place};
use crate::procs::{Kind, Proc};
use crate::role::Used;
use crate::server::Named;
use crate::source::Src;

/// A built-in block call: (stream, block, settings).
type Use = (String, String, Value);

/// Everything of the solution at `root` but the stream trees; for a
/// project folder of several servers (no `server.yaml` of its own) the
/// project overview (`crate::project`).
pub fn overview(root: &Path) -> Result<Value, Vec<Diagnostic>> {
    if !crate::source::is_authoring(root)
        && let Some(project) = crate::project::overview(root)?
    {
        return Ok(project);
    }
    server(root)
}

/// The overview of one server's solution.
pub(crate) fn server(root: &Path) -> Result<Value, Vec<Diagnostic>> {
    let mut problems = Vec::new();
    let parsed = parse(root, &mut problems)?;
    let mut visit = Visit {
        parsed: &parsed,
        stream: String::new(),
        calls: BTreeMap::new(),
        uses: Vec::new(),
    };
    for stream in &parsed.streams {
        visit.stream.clone_from(&stream.name);
        visit.list(&stream.procs, &[]);
        visit.list(&stream.after, &[]);
    }
    let unused = crate::unused::unused(&parsed);
    let (streams, library) = (streams(&parsed), library(&parsed, &visit.calls, &unused));
    let known = crate::producers::Known::new(&parsed);
    let (profiles, profile_types) = crate::profile_types::overview(&known);
    let warnings = crate::unused::overview(&parsed, &known);
    let server = parsed.server.as_ref();
    let roles: Vec<Value> = (server.iter().flat_map(|s| &s.roles))
        .map(|(name, streams)| json!({"name": name, "streams": streams}))
        .collect();
    let named = |entries: Option<&Vec<Named>>| -> Vec<Value> {
        (entries.into_iter().flatten())
            .map(|n| json!({"name": n.name, "value": n.value, "source": place(&n.src), "usedBy": used_by(n, &visit.uses)}))
            .collect()
    };
    Ok(json!({
        "server": server.map(|s| json!({"name": s.name, "title": s.title, "task": s.task,
                                        "budgetMs": s.limits.budget, "http": s.http.as_ref().map(|(h, _)| &h.value),
                                        "source": place(&s.src)})),
        "roles": roles, "streams": streams, "library": library,
        "formulaSets": formula_sets(&parsed, &visit.calls, &unused), "blocks": crate::library_blocks::overview(&parsed),
        "stores": stores(server, &visit.uses), "data": named(server.map(|s| &s.data)),
        "models": named(server.map(|s| &s.models)), "rules": named(server.map(|s| &s.rules)),
        "profiles": profiles, "profileTypes": profile_types,
        "settings": named(server.map(|s| &s.settings)), "secrets": named(server.map(|s| &s.secrets)),
        "scaling": server.and_then(|s| s.scaling.as_ref()).map(|n| &n.value),
        "problems": problems.iter().map(problem).collect::<Vec<_>>(), "warnings": warnings,
    }))
}

/// The streams with what a list of servers and entrypoints shows: an
/// entrypoint is a stream with a trigger of its own (not `via`, not `run`).
fn streams(parsed: &Parsed) -> Vec<Value> {
    (parsed.streams.iter())
        .map(|s| {
            let input = &s.input;
            let entrypoint = !matches!(input.trigger.as_str(), "via" | "run");
            let tenants = input.trigger == "cron" && input.spec.contains_key("tenants");
            json!({"name": s.name, "title": s.title, "source": place(&s.src), "trigger": input.trigger,
                   "summary": input.summary, "roles": roles_of(parsed, &s.name), "processors": s.procs.len(),
                   "channel": s.channel, "budgetMs": input.budget_ms, "runs": input.feed_else,
                   "entrypoint": entrypoint, "tenants": tenants, "routes": routes(input),
                   "answersAt": answers_at(parsed, s)})
        })
        .collect()
}

/// `METHOD /path` of each HTTP route of an input (one entrypoint each).
pub(crate) fn routes(input: &crate::input::Input) -> Vec<String> {
    (input.routes.iter())
        .map(|(method, path)| format!("{method} {path}"))
        .collect()
}

/// `once`: the caller gets the answer before the rest runs (a part after
/// the response — its own or of a stream it runs —, or an own background
/// pool); `end`: after everything.
pub(crate) fn answers_at(parsed: &Parsed, stream: &crate::stream::Stream) -> &'static str {
    let spec = &stream.input.spec;
    let routed = spec.get("routeBy").and_then(|r| r.get("pipelines"));
    let named = [routed, spec.get("tenantPipelines")].into_iter().flatten();
    let others: Vec<&str> = (named.filter_map(Value::as_object))
        .flat_map(|m| m.values().filter_map(Value::as_str))
        .chain(stream.input.feed_else.as_deref())
        .collect();
    let later = |s: &crate::stream::Stream| !s.after.is_empty();
    let runs_later = (parsed.streams.iter()).any(|s| others.contains(&s.name.as_str()) && later(s));
    if later(stream) || runs_later || spec.contains_key("background") {
        "once"
    } else {
        "end"
    }
}

fn library(parsed: &Parsed, calls: &BTreeMap<String, Vec<Value>>, unused: &Used) -> Vec<Value> {
    (parsed.library.resources.iter())
        .map(|r| {
            json!({"key": r.key(), "label": r.label, "version": r.version, "library": r.library, "title": r.title,
                   "source": place(&r.src), "reads": r.reads, "writes": r.writes, "tests": r.tests.is_some(),
                   "usedBy": calls.get(&r.key()).cloned().unwrap_or_default(),
                   "unused": unused.resources.contains(&r.key())})
        })
        .collect()
}

/// The formula sets of the library with the streams that call them.
fn formula_sets(
    parsed: &Parsed,
    calls: &BTreeMap<String, Vec<Value>>,
    unused: &Used,
) -> Vec<Value> {
    (parsed.library.formula_sets.iter())
        .map(|set| {
            let consumers = calls
                .get(&format!("formula:{}", set.name))
                .cloned()
                .unwrap_or_default();
            json!({"name": set.name, "version": parsed.library.set_versions.get(&set.name),
                   "source": place(&set.src), "consumers": consumers, "unused": unused.sets.contains(&set.name)})
        })
        .collect()
}

/// Walks the processors of every stream: resource calls and block uses.
struct Visit<'a> {
    parsed: &'a Parsed,
    stream: String,
    /// Resource key (`formula:<set>` for a formula set) → where it is called.
    calls: BTreeMap<String, Vec<Value>>,
    uses: Vec<Use>,
}

impl Visit<'_> {
    fn list(&mut self, procs: &[Proc], trail: &[String]) {
        for proc in procs {
            match &proc.kind {
                Kind::Resource { label, version } => {
                    let Ok(resource) = self.parsed.library.find(label, version.as_deref()) else {
                        continue;
                    };
                    let key = resource.key();
                    let call = json!({"stream": self.stream, "file": proc.src.file, "line": proc.src.line});
                    self.calls.entry(key.clone()).or_default().push(call);
                    if !trail.contains(&key) {
                        let inner: Vec<String> = trail.iter().cloned().chain([key]).collect();
                        self.list(&resource.procs, &inner);
                    }
                }
                Kind::Block { block, body, .. } => {
                    let used = (self.stream.clone(), block.clone(), body.clone());
                    self.uses.push(used);
                }
                Kind::Branch(lanes) => lanes.iter().for_each(|lane| self.list(lane, trail)),
                Kind::If {
                    then, otherwise, ..
                } => {
                    self.list(then, trail);
                    self.list(otherwise, trail);
                }
                Kind::Switch(cases) => cases.iter().for_each(|c| self.list(&c.procs, trail)),
                Kind::FormulaSet { set, settings } => self.formula_call(set, settings, &proc.src),
                Kind::Script { .. } => {}
            }
        }
    }

    /// A call of a formula set; one that names its step or binds names says so.
    fn formula_call(&mut self, set: &str, settings: &Map<String, Value>, src: &Src) {
        let mut call = json!({"stream": self.stream, "file": src.file, "line": src.line});
        for key in ["name", "bind"] {
            if let Some(value) = settings.get(key) {
                call[key] = value.clone();
            }
        }
        self.calls
            .entry(format!("formula:{set}"))
            .or_default()
            .push(call);
    }
}

/// Stores with the streams whose block settings name them.
fn stores(server: Option<&crate::server::Server>, uses: &[Use]) -> Vec<Value> {
    (server.into_iter().flat_map(|s| &s.stores))
        .map(|n| {
            let streams: BTreeSet<&String> = (uses.iter())
                .filter(|(_, _, body)| {
                    let mut found = BTreeSet::new();
                    strings(body, &mut found);
                    found.contains(&n.name)
                })
                .map(|(stream, _, _)| stream)
                .collect();
            json!({"name": n.name, "value": n.value, "source": place(&n.src), "usedBy": streams})
        })
        .collect()
}

/// The streams that use a named entry: by its name (`data: <name>`,
/// `rules: {set: <name>}`) or by one of its files in their settings.
fn used_by(entry: &Named, uses: &[Use]) -> Vec<String> {
    let mut files = BTreeSet::new();
    strings(&entry.value, &mut files);
    let streams: BTreeSet<&String> = (uses.iter())
        .filter(|(_, block, body)| {
            let by_name = match block.as_str() {
                "data" => body.as_str() == Some(entry.name.as_str()),
                "rules" => body.get("set").and_then(Value::as_str) == Some(entry.name.as_str()),
                _ => false,
            };
            let mut found = BTreeSet::new();
            strings(body, &mut found);
            by_name || found.iter().any(|s| files.contains(s))
        })
        .map(|(stream, _, _)| stream)
        .collect();
    streams.into_iter().cloned().collect()
}

fn strings(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            out.insert(text.clone());
        }
        Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// The roles a stream runs on.
pub(crate) fn roles_of(parsed: &Parsed, stream: &str) -> Vec<String> {
    (parsed.server.iter().flat_map(|s| &s.roles))
        .filter(|(_, streams)| streams.iter().any(|s| s == stream))
        .map(|(role, _)| role.clone())
        .collect()
}

/// Blocks of the solution (`kind: Block` in its YAML) and plugins are units.
pub(crate) fn levels(parsed: &Parsed) -> Levels {
    let mut units: BTreeSet<String> = (parsed.server.iter().flat_map(|s| &s.plugins))
        .map(|p| p.name.clone())
        .collect();
    for doc in documents(parsed) {
        let name = doc.pointer("/metadata/name").and_then(Value::as_str);
        if let (Some("Block" | "Plugin"), Some(name)) =
            (doc.get("kind").and_then(Value::as_str), name)
        {
            units.insert(name.to_owned());
        }
    }
    units.extend(parsed.library.blocks.iter().map(|b| b.name.clone()));
    Levels { units }
}

/// The documents of today's form among the copied YAML files; a data file
/// (no `apiVersion` or `kind`, `decyra_model::data_file`) has none.
pub(crate) fn documents(parsed: &Parsed) -> Vec<Value> {
    let yaml = (parsed.tree.others.iter()).filter(|f| crate::source::is_yaml(f));
    (yaml.filter_map(|file| std::fs::read_to_string(parsed.root.join(file)).ok()))
        .filter_map(|text| crate::source::documents(&text))
        .flatten()
        .filter(|doc| doc.get("apiVersion").is_some() || doc.get("kind").is_some())
        .collect()
}

/// A problem as the workbench reports it.
pub(crate) fn problem(d: &Diagnostic) -> Value {
    let position = d.position.map(|p| (p.line, p.column));
    json!({"code": d.code.as_str(), "file": d.file, "line": position.map(|p| p.0),
           "column": position.map(|p| p.1), "message": d.message})
}
