//! Named settings of a built-in block in the library: `blocks: {<name>:
//! {fuzzy: {model: …}}}` (one key, the block, with its settings; an entry
//! with `implementation` is a block implemented by a resource,
//! `crate::blocks`). A stream calls one as a step — `block: <name>` with
//! the step's settings beside it, or `block: {use: <name>, …}` — and the
//! call's settings replace the library's key by key. Scripts and formulas
//! call it by name (`BLOCK("<name>", …)`): the names they call literally
//! become the `blocks` of a generated `kind: Script` (`calls.rs`).

use decyra_model::Code;
use serde_json::{Map, Value, json};

use crate::fields::{At, Problems, is_name};
use crate::library::Library;
use crate::procs::{Kind, Proc};
use crate::server::Named;
use crate::source::Src;
use crate::stream::Stream;

mod calls;
mod rhai;
mod set_types;
mod usage;

pub(crate) use calls::write;
pub(crate) use rhai::check;
pub(crate) use set_types::check as check_set_types;
pub(crate) use usage::{overview, uses};

/// One named block of the library.
pub(crate) struct Def {
    pub name: String,
    /// The built-in block (maybe with `@version`).
    pub block: String,
    pub settings: Map<String, Value>,
    pub src: Src,
}

/// Moves the named block settings among `library.blocks[first..]` into
/// `library.defs`; a name taken twice is a problem.
pub(crate) fn split(library: &mut Library, first: usize, p: &mut Problems) {
    let added = library.blocks.split_off(first);
    for entry in added {
        let Some(def) = def(&entry) else {
            library.blocks.push(entry);
            continue;
        };
        let taken = (library.defs.iter().map(|d| &d.name))
            .chain(library.blocks.iter().map(|b| &b.name))
            .any(|n| *n == def.name);
        if taken || !is_name(&def.name) || def.name.contains('@') {
            let message = format!(
                "blocks '{}': expected a name of a-z, 0-9, '-', '_' that the library uses once",
                def.name
            );
            p.push(def.src.problem(Code::Authoring, message));
            continue;
        }
        library.defs.push(def);
    }
}

/// `{<block>: {settings}}`: one key, no `implementation`.
fn def(entry: &Named) -> Option<Def> {
    let map = entry.value.as_object().filter(|m| m.len() == 1)?;
    let (block, settings) = map.iter().next()?;
    if block == "implementation" {
        return None;
    }
    Some(Def {
        name: entry.name.clone(),
        block: block.clone(),
        settings: settings.as_object()?.clone(),
        src: entry.src.clone(),
    })
}

/// True for a call of a library block: `block: <name>` or `block: {use:
/// …}`; false for the `block` node itself.
pub(crate) fn is_call(map: &Map<String, Value>) -> bool {
    match map.get("block") {
        Some(Value::String(_)) => true,
        Some(Value::Object(inner)) => inner.contains_key("use"),
        _ => false,
    }
}

/// `block: <name>` (settings beside it, `if` taken by the processor) or
/// `block: {use: <name>, …}`.
pub(crate) fn call(map: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<Kind> {
    let (name, settings) = match map.get("block")? {
        Value::String(name) => {
            let beside = map
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "block" | "if"));
            (
                name.clone(),
                beside.map(|(k, v)| (k.clone(), v.clone())).collect(),
            )
        }
        Value::Object(inner) => {
            let mut settings = inner.clone();
            let name = settings.remove("use");
            let Some(Value::String(name)) = name.filter(|_| map.len() == 1) else {
                let message = "block: expected `{use: <name of a block of the library>, …}` and no key beside it";
                p.push(at.key("block").problem(Code::Authoring, message));
                return None;
            };
            (name, settings)
        }
        _ => return None,
    };
    Some(Kind::Block {
        block: String::new(),
        body: Value::Object(settings),
        library: Some(name),
    })
}

/// Fills every library block call of the resources and streams with its
/// block and settings; a call of an unknown name is a problem and goes.
pub(crate) fn resolve(library: &mut Library, streams: &mut [Stream], p: &mut Problems) {
    let defs = std::mem::take(&mut library.defs);
    for resource in &mut library.resources {
        list(&defs, &mut resource.procs, p);
    }
    for stream in streams {
        list(&defs, &mut stream.procs, p);
        list(&defs, &mut stream.after, p);
    }
    library.defs = defs;
}

fn list(defs: &[Def], procs: &mut Vec<Proc>, p: &mut Problems) {
    procs.retain_mut(|proc| one(defs, proc, p));
}

fn one(defs: &[Def], proc: &mut Proc, p: &mut Problems) -> bool {
    match &mut proc.kind {
        Kind::Block {
            block,
            body,
            library: Some(name),
        } if block.is_empty() => {
            let Some(def) = defs.iter().find(|d| d.name == *name) else {
                let message = format!("no block '{name}' in the library (blocks:)");
                p.push(proc.src.problem(Code::UnknownResource, message));
                return false;
            };
            if rhai::is_rhai(&def.block)
                && let Some(message) = rhai::fixed(def, body)
            {
                p.push(proc.src.problem(Code::Authoring, message));
                return false;
            }
            *body = Value::Object(merged(def, body));
            block.clone_from(&def.block);
        }
        Kind::Branch(lanes) => lanes.iter_mut().for_each(|lane| list(defs, lane, p)),
        Kind::If {
            then, otherwise, ..
        } => {
            list(defs, then, p);
            list(defs, otherwise, p);
        }
        Kind::Switch(cases) => (cases.iter_mut()).for_each(|c| list(defs, &mut c.procs, p)),
        _ => {}
    }
    true
}

/// The library's settings, then the call's, key by key; settings that
/// read `${input…}` serve script calls only. The step is named after the
/// library entry unless the call names it.
fn merged(def: &Def, call: &Value) -> Map<String, Value> {
    let mut body: Map<String, Value> = (def.settings.iter())
        .filter(|(_, v)| !reads_input(v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    body.extend(
        call.as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    body.entry("name").or_insert_with(|| json!(def.name));
    body
}

/// A template of the value a script passes (`${input}`, `${input.rows}`).
fn reads_input(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("${input"),
        Value::Array(items) => items.iter().any(reads_input),
        _ => false,
    }
}
