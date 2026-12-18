//! Steps become nodes when the bundle loads: the node id is the value
//! name, a node depends on the earlier steps whose values it reads,
//! `defaults` fill in what a step leaves out, and step names in
//! expressions become `nodes.<name>`. A `respond` or `rhai` step depends on
//! every earlier step: the answer waits for what comes before it, and a
//! script may read anything. A `formula` step depends on the steps its
//! formula (or the formulas of its `set`) names (`source_event.t * 1000`, see
//! `formula.rs`), a name in its `bind` read as the step it is bound to.
//! A step calling a bundle block becomes a `block` node; the engine binds its inputs
//! (`crate::steps::check`). A step with `after` also waits for the steps
//! it names, and a `rhai` or `respond` step with `after` waits only for
//! those and the values it reads: an explicit order, e.g. from a compiler.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use super::{RESERVED, Step, formula, is_value_name, rewrite, split_reference};
use crate::bundle::Bundle;
use crate::diagnostic::{Code, Diagnostic};
use crate::pipeline::{Node, PipelineSpec};

pub(crate) fn lower(bundle: &mut Bundle, diagnostics: &mut Vec<Diagnostic>) {
    let Bundle {
        pipelines,
        blocks,
        sources,
        ..
    } = bundle;
    for resource in pipelines.values_mut() {
        if resource.spec.steps.is_empty() {
            continue;
        }
        let block_keys: Vec<&String> = blocks.keys().collect();
        match lower_pipeline(&resource.spec, &block_keys) {
            Ok(nodes) => resource.spec.nodes = nodes,
            Err(problems) => {
                let origin = &resource.origin;
                let map = sources.get(&origin.file);
                for (code, path, message) in problems {
                    let position = map.and_then(|m| m.position(origin.document, &path));
                    let diagnostic = Diagnostic::new(code, origin, message);
                    diagnostics.push(diagnostic.located(&origin.file, position));
                }
            }
        }
    }
}

type Problem = (Code, String, String);

/// Steps lowered to nodes outside a pipeline, e.g. by a compiler that puts
/// them into a block (`Implementation::Composite`); a problem is
/// `<path>: <message>` with the path of `spec.steps[i]`.
pub fn lower_steps(steps: Vec<Step>, blocks: &[&String]) -> Result<Vec<Node>, Vec<String>> {
    let spec = PipelineSpec {
        timeout_ms: 0,
        background_timeout_ms: 0,
        parts: Vec::new(),
        nodes: Vec::new(),
        steps,
        defaults: super::StepDefaults::default(),
        replace_gauges: Vec::new(),
    };
    lower_pipeline(&spec, blocks).map_err(|problems| {
        (problems.into_iter())
            .map(|(_, path, message)| format!("{path}: {message}"))
            .collect()
    })
}

fn lower_pipeline(spec: &PipelineSpec, blocks: &[&String]) -> Result<Vec<Node>, Vec<Problem>> {
    if !spec.nodes.is_empty() {
        let message = "expected either steps or nodes, found both".to_owned();
        return Err(vec![(Code::Step, "spec.nodes".to_owned(), message)]);
    }
    let names: Vec<&str> = spec.steps.iter().map(Step::value_name).collect();
    let mut problems = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let path = format!("spec.steps[{i}]");
        if !is_value_name(name) || RESERVED.contains(name) {
            let message = format!(
                "expected a value name [a-z][a-z0-9_]* other than {RESERVED:?}, found '{name}'"
            );
            problems.push((Code::Name, path, message));
        } else if names[..i].contains(name) {
            let first = names.iter().position(|n| n == name).unwrap_or_default();
            let message = format!("value '{name}' is already produced by step {}", first + 1);
            problems.push((Code::Duplicate, path, message));
        }
    }
    let nodes = (spec.steps.iter().enumerate())
        .map(|(i, step)| lower_step(i, step, &names[..i], spec, blocks))
        .collect::<Result<Vec<_>, _>>();
    match nodes {
        Ok(nodes) if problems.is_empty() => Ok(nodes),
        Ok(_) => Err(problems),
        Err(problem) => {
            problems.push(problem);
            Err(problems)
        }
    }
}

fn lower_step(
    index: usize,
    step: &Step,
    earlier: &[&str],
    spec: &PipelineSpec,
    blocks: &[&String],
) -> Result<Node, Problem> {
    let known = |name: &str| earlier.contains(&name);
    if let Some(name) = dangling(step, &known) {
        let message = format!("reads '{name}', which no earlier step produces");
        return Err((Code::UnknownValue, format!("spec.steps[{index}]"), message));
    }
    let (when, mut config, used) = rewrite_step(step, &known);
    let mut kind = step.block.clone();
    if !matches!(step.block_name(), "rhai" | "respond")
        && let Some(key) = block_key(step, blocks)
    {
        let path = format!("spec.steps[{index}].{}.block", step.block);
        if config.insert("block".into(), Value::String(key)).is_some() {
            let message = "a block step cannot take an argument named 'block'".to_owned();
            return Err((Code::Step, path, message));
        }
        kind = "block".into();
    }
    check_after(index, step, earlier)?;
    // `after` replaces the wait for every earlier step (an explicit order).
    let all = matches!(step.block_name(), "rhai" | "respond") && step.after.is_empty();
    let depends_on = (earlier.iter())
        .filter(|name| all || used.contains(**name) || step.after.iter().any(|a| a == **name))
        .map(|name| (*name).to_owned())
        .collect();
    Ok(Node {
        id: step.value_name().to_owned(),
        kind,
        depends_on,
        when,
        timeout_ms: step.timeout_ms.or(spec.defaults.timeout_ms),
        part: step.part.clone(),
        authored_at: step.authored_at.clone(),
        on_error: (step.on_error.clone())
            .or_else(|| spec.defaults.on_error.clone())
            .unwrap_or_default(),
        config,
    })
}

/// Every step named in `after` comes earlier.
fn check_after(index: usize, step: &Step, earlier: &[&str]) -> Result<(), Problem> {
    match step
        .after
        .iter()
        .find(|name| !earlier.contains(&name.as_str()))
    {
        None => Ok(()),
        Some(name) => {
            let path = format!("spec.steps[{index}].{}.after", step.block);
            let message = format!("after: '{name}' is not an earlier step");
            Err((Code::LateValue, path, message))
        }
    }
}

/// The condition and the arguments with step names rewritten, and the
/// earlier steps they read.
fn rewrite_step(
    step: &Step,
    known: &dyn Fn(&str) -> bool,
) -> (Option<String>, Map<String, Value>, BTreeSet<String>) {
    let mut used = BTreeSet::new();
    let when = step.when.as_deref().map(|source| {
        let (text, names) = rewrite::expression(source, known);
        used.extend(names);
        text
    });
    let is_formula = step.block_name() == formula::FORMULA;
    let mut config = Map::new();
    for (key, value) in &step.args {
        // A formula step's formulas are read through its `bind`, below.
        let mut through_bind = BTreeSet::new();
        let into = if is_formula && [formula::FORMULA, formula::SET].contains(&key.as_str()) {
            &mut through_bind
        } else {
            &mut used
        };
        config.insert(key.clone(), rewritten(value, known, into));
    }
    if is_formula {
        formula::reads(&step.args, known, &mut used);
    }
    (when, config, used)
}

/// A step argument with step names rewritten in its expressions; plain
/// references to earlier steps count as used.
fn rewritten(value: &Value, known: &dyn Fn(&str) -> bool, used: &mut BTreeSet<String>) -> Value {
    match value {
        Value::String(text) if text.contains("${") => {
            let (text, names) = rewrite::template(text, known);
            used.extend(names);
            Value::String(text)
        }
        Value::String(text) => {
            if let Some((root, _)) = split_reference(text).filter(|(root, _)| known(root)) {
                used.insert(root.to_owned());
            }
            value.clone()
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| rewritten(v, known, used)).collect())
        }
        Value::Object(map) => Value::Object(
            (map.iter())
                .map(|(k, v)| (k.clone(), rewritten(v, known, used)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The bundle block a step calls (`name@version`): the exact version, or
/// the highest one whose version starts with the given parts.
pub(crate) fn block_key(step: &Step, blocks: &[&String]) -> Option<String> {
    let name = step.block_name();
    (blocks.iter())
        .filter_map(|key| {
            let (block, version) = key.split_once('@')?;
            let fits = block == name
                && step
                    .version()
                    .is_none_or(|want| version_fits(want, version));
            fits.then_some((crate::block::semver(version)?, (*key).clone()))
        })
        .max()
        .map(|(_, key)| key)
}

/// `1` fits 1.x.y, `1.2` fits 1.2.x, `1.2.0` only itself.
pub fn version_fits(want: &str, have: &str) -> bool {
    let have: Vec<&str> = have.split('.').collect();
    let want: Vec<&str> = want.split('.').collect();
    want.len() <= have.len() && want.iter().zip(&have).all(|(w, h)| w == h)
}

/// A generated step name (`<name>__<n>`, what the authoring form names its
/// versions) that the condition or a template reads at its root although no
/// earlier step produces it: the run would fail on it, or skip it silently.
fn dangling(step: &Step, known: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut texts: Vec<&str> = step.when.iter().map(String::as_str).collect();
    let mut stack: Vec<&Value> = step.args.values().collect();
    while let Some(value) = stack.pop() {
        match value {
            Value::String(text) if text.contains("${") => texts.push(text),
            Value::Array(items) => stack.extend(items),
            Value::Object(map) => stack.extend(map.values()),
            _ => {}
        }
    }
    texts
        .into_iter()
        .find_map(|text| generated_roots(text).find(|name| !known(name)))
}

/// Root identifiers of the form `<name>__<digits>` in a text.
fn generated_roots(text: &str) -> impl Iterator<Item = String> + '_ {
    let bytes = text.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < bytes.len() {
            if !word(bytes[i]) || (i > 0 && (word(bytes[i - 1]) || bytes[i - 1] == b'.')) {
                i += 1;
                continue;
            }
            let start = i;
            while i < bytes.len() && word(bytes[i]) {
                i += 1;
            }
            let name = &text[start..i];
            let generated = name.rsplit_once("__").is_some_and(|(stem, n)| {
                !stem.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
            });
            if generated && name.as_bytes()[0].is_ascii_lowercase() {
                return Some(name.to_owned());
            }
        }
        None
    })
}
