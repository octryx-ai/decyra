//! A stream becomes today's `kind: Entrypoint` and `kind: Pipeline` (named
//! like the stream); a resource with `tests` becomes a pipeline of its own
//! steps and a `kind: TestSuite` with its cases.

use serde_json::{Map, Value, json};

use decyra_model::Code;

use crate::emit::{OUT_DIR, Writer, json as to_json};
use crate::expand::{Ctx, Expander, Flat};
use crate::fields::Problems;
use crate::library::{Library, Resource};
use crate::server::Server;
use crate::source::Src;
use crate::stream::Stream;

/// The script every placeholder of a resource test runs: no value.
pub(crate) const UNSET: &str = "decyra-unset";

pub(crate) struct Env<'a> {
    pub lib: &'a Library,
    pub server: Option<&'a Server>,
    pub root: &'a crate::shared::Root,
    /// The cases of the files resources name with `tests:`, by path.
    pub cases: &'a std::collections::BTreeMap<String, crate::include::Cases>,
}

/// The stream's steps in order: pipeline, response, after the response.
pub(crate) fn expand<'a>(stream: &Stream, env: &Env<'a>) -> Expander<'a> {
    let mut x = Expander::new(env.lib, env.server, env.root, &stream.name);
    let top = Ctx::default();
    x.procs(&stream.procs, &top);
    if let Some((respond, src)) = &stream.respond {
        let body = respond_body(respond, &x);
        x.emit("respond", body, src, &top, None);
    }
    x.procs(&stream.after, &top);
    x
}

/// `body: <field>` answers that field; anything else is today's template.
fn respond_body(respond: &Map<String, Value>, x: &Expander) -> Map<String, Value> {
    let mut body = respond.clone();
    if let Some(Value::String(text)) = body.get("body")
        && !text.contains("${")
        && decyra_model::steps::split_reference(text)
            .is_some_and(|(root, _)| x.available(root, &Ctx::default()))
    {
        let reference = format!("${{{text}}}");
        body.insert("body".into(), json!(reference));
    }
    body.entry("body").or_insert(Value::Null);
    body
}

/// Writes the stream's entrypoint and pipeline; its scripts go to `scripts`.
pub(crate) fn write(
    stream: &Stream,
    env: &Env,
    w: &mut Writer,
    scripts: &mut Scripts,
    p: &mut Problems,
) {
    let x = expand(stream, env);
    let file = format!("{OUT_DIR}/streams/{}.yaml", stream.name);
    if !matches!(stream.input.trigger.as_str(), "via" | "run") {
        fallback_file(stream, env, p);
        for (name, spec) in entrypoints(stream, env) {
            let spec = Value::Object(spec);
            w.whole(&file, "Entrypoint", &name, &spec, &stream.input.src);
        }
    }
    if stream.input.feed_else.is_some() {
        if !x.out.is_empty() {
            let message = format!(
                "stream '{}': a feed or an input with `runs` has no processors",
                stream.name
            );
            p.push(stream.src.problem(Code::Authoring, message));
        }
        return;
    }
    let head = head(stream, env);
    pipeline(w, &file, &stream.name, &head, &x, &stream.src);
    sets(w, &stream.name, &x, env);
    merge(scripts, x.scripts);
    p.extend(x.problems);
}

/// A fallback script is a file of the solution (copied into the bundle).
fn fallback_file(stream: &Stream, env: &Env, p: &mut Problems) {
    let file = (stream.input.spec)
        .get("fallbackResponse")
        .and_then(|f| f.pointer("/script/file"))
        .and_then(Value::as_str);
    if let Some(file) = file.filter(|f| !env.root.join(f).is_file()) {
        let message = format!("fallback script '{file}' is not in the solution");
        p.push(stream.input.src.problem(Code::MissingFile, message));
    }
}

/// The entrypoint spec: the input's, the pipeline (the stream, or for a
/// feed its `else` stream) and the server's tenant field.
fn entrypoint(stream: &Stream, env: &Env) -> Map<String, Value> {
    let mut spec = stream.input.spec.clone();
    let target = (stream.input.feed_else.clone()).unwrap_or_else(|| stream.name.clone());
    spec.insert("pipelineRef".into(), json!(target));
    if let Some(field) = env.server.and_then(|s| s.tenant_field.as_ref())
        && matches!(stream.input.trigger.as_str(), "http" | "feed")
    {
        spec.entry("tenantField").or_insert_with(|| json!(field));
    }
    spec
}

/// One entrypoint per route of an `http` list (`<stream>`, `<stream>-2`,
/// …), each with the input's settings; the others share the first's pool.
fn entrypoints(stream: &Stream, env: &Env) -> Vec<(String, Map<String, Value>)> {
    let first = entrypoint(stream, env);
    if stream.input.routes.len() < 2 {
        return vec![(stream.name.clone(), first)];
    }
    let each = |(i, (method, path)): (usize, &(String, String))| {
        let mut spec = first.clone();
        spec.insert("method".into(), json!(method));
        spec.insert("path".into(), json!(path));
        if i == 0 {
            return (stream.name.clone(), spec);
        }
        if spec.remove("background").is_some() {
            spec.insert("backgroundRef".into(), json!(stream.name));
        }
        (format!("{}-{}", stream.name, i + 1), spec)
    };
    stream.input.routes.iter().enumerate().map(each).collect()
}

/// Budget, time after the response, step defaults: the stream's, else the
/// server's `limits`.
fn head(stream: &Stream, env: &Env) -> Map<String, Value> {
    let limits = env.server.map(|s| &s.limits);
    let mut head = Map::new();
    let budget = (stream.input.budget_ms).or_else(|| limits.and_then(|l| l.budget));
    head.extend(budget.map(|ms| ("timeoutMs".to_owned(), json!(ms))));
    let after = (stream.after_ms).or_else(|| limits.and_then(|l| l.after_response));
    head.extend(after.map(|ms| ("backgroundTimeoutMs".to_owned(), json!(ms))));
    let step = (limits.and_then(|l| l.step)).map(|ms| json!({"timeoutMs": ms}));
    let defaults = stream.defaults.clone().or(step);
    head.extend(defaults.map(|d| ("defaults".to_owned(), d)));
    let gauges = stream.replace_gauges.clone();
    head.extend(gauges.map(|g| ("replaceGauges".to_owned(), g)));
    head
}

/// Script resources: name → file, where first used.
pub(crate) type Scripts = std::collections::BTreeMap<String, (String, Src)>;

/// The first use of a script stays its place.
fn merge(scripts: &mut Scripts, more: Scripts) {
    for (name, found) in more {
        scripts.entry(name).or_insert(found);
    }
}

fn pipeline(
    w: &mut Writer,
    file: &str,
    name: &str,
    head: &Map<String, Value>,
    x: &Expander,
    src: &Src,
) {
    let out = w.doc(file, "Pipeline", name, src);
    for (key, value) in head {
        out.field(2, key, value, Some(src));
    }
    if !x.parts.is_empty() {
        let parts: Vec<Value> = (x.parts.iter())
            .map(|(name, title, section)| {
                let mut part = json!({"name": name});
                if let Some(title) = title {
                    part["purpose"] = json!(title);
                }
                if let Some(section) = section {
                    part["section"] = json!(section);
                }
                part
            })
            .collect();
        out.field(2, "parts", &Value::Array(parts), Some(src));
    }
    out.line("  steps:", Some(src));
    for flat in &x.out {
        let step = step(flat);
        out.line(&format!("    - {}", to_json(&step)), Some(&flat.src));
    }
    for flat in &x.out {
        w.step(name, &flat.name, &flat.src);
    }
}

/// Where the entries of each library formula set of the pipeline are.
fn sets(w: &mut Writer, pipeline: &str, x: &Expander, env: &Env) {
    for (step, set) in &x.sets {
        w.set_step(set, pipeline, step);
        if let Some(entries) = env.lib.set_entries.get(set) {
            w.formula(pipeline, step, entries);
        }
    }
}

fn step(flat: &Flat) -> Value {
    let mut call = Map::new();
    call.insert(flat.block.clone(), Value::Object(flat.body.clone()));
    Value::Object(call)
}

/// A resource with `tests`: its steps after one placeholder per field it
/// reads (a case sets them with `given`), and the cases as a suite.
pub(crate) fn resource_tests(
    resource: &Resource,
    env: &Env,
    w: &mut Writer,
    scripts: &mut Scripts,
    p: &mut Problems,
) {
    let Some(cases) = crate::suites::of_resource(resource, env, p) else {
        return;
    };
    let name = format!(
        "resource-{}-{}",
        resource.label,
        resource.version.replace('.', "-")
    );
    let mut x = Expander::new(env.lib, env.server, env.root, &name);
    let top = Ctx::default();
    for read in resource
        .reads
        .iter()
        .flatten()
        .filter(|r| !decyra_model::steps::ROOTS.contains(&r.as_str()))
    {
        let body = Map::from_iter([
            ("name".into(), json!(read)),
            ("scriptRef".into(), json!(UNSET)),
        ]);
        x.emit("rhai", body, &resource.src, &top, None);
    }
    x.resource(
        &resource.label,
        Some(&resource.version),
        None,
        &resource.src,
        &top,
    );
    let file = format!("{OUT_DIR}/resources/{name}.yaml");
    pipeline(w, &file, &name, &Map::new(), &x, &resource.src);
    sets(w, &name, &x, env);
    let cases = crate::suites::placed(&name, cases, w);
    let suite = json!({"pipeline": name, "cases": cases});
    w.whole(&file, "TestSuite", &name, &suite, &resource.src);
    merge(scripts, x.scripts);
    let unset = (format!("{OUT_DIR}/unset.rhai"), resource.src.clone());
    scripts.entry(UNSET.to_owned()).or_insert(unset);
    p.extend(x.problems);
}
