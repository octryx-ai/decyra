//! Processors: what a pipeline, an `after_response` list or a library
//! resource holds. Each item is a mapping with one main key — `resource`,
//! `script`, `formula` (a formula set by name, or `{set, name, bind}`),
//! `block` (a block of the library by name), `branch`, `switch`, a
//! condition (`if` with `then`/`else`) or the call of a built-in block by
//! its name with its settings, exactly as a step of today's pipeline.

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::fields::{At, Problems, known_keys, map, text};
use crate::source::Src;

pub(crate) struct Proc {
    pub kind: Kind,
    /// Condition of a `resource`, `script` or `branch`; a built-in block
    /// keeps its own `if` in its settings.
    pub when: Option<String>,
    /// The phase it belongs to (`section: Merkmale`); for people and flow
    /// charts only, it changes no compiled step.
    pub section: Option<String>,
    pub src: Src,
    /// A resource used with `prefix` or `bind` (`resource: {use, …}`).
    pub using: Option<crate::resource_use::Use>,
}

pub(crate) enum Kind {
    /// A library resource, inlined: `label` or `label@version`.
    Resource {
        label: String,
        version: Option<String>,
    },
    /// A Rhai script file; `extra` are further settings of the `rhai` step.
    Script {
        file: String,
        name: Option<String>,
        extra: Map<String, Value>,
    },
    /// A formula set of the library by name, with the step's own settings
    /// (`name`, `bind`, `if`).
    FormulaSet {
        set: String,
        settings: Map<String, Value>,
    },
    /// A built-in block with its settings (a mapping, or the sugar forms
    /// `data: <name>`); for a block of the library (`block: <name>`) its
    /// name, the block and settings filled in by `crate::library_blocks`.
    Block {
        block: String,
        body: Value,
        library: Option<String>,
    },
    /// Parallel lanes, each in order.
    Branch(Vec<Vec<Proc>>),
    If {
        when: String,
        then: Vec<Proc>,
        otherwise: Vec<Proc>,
    },
    /// The first case whose `check` holds; a case without one is the default.
    Switch(Vec<Case>),
}

pub(crate) struct Case {
    pub check: Option<String>,
    pub procs: Vec<Proc>,
}

/// A list of processors; missing or `null` is an empty list.
pub(crate) fn procs(value: Option<&Value>, at: &At, p: &mut Problems) -> Vec<Proc> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => (items.iter().enumerate())
            .filter_map(|(i, item)| proc(item, &at.index(i), p))
            .collect(),
        Some(_) => {
            p.push(at.problem(Code::Authoring, "expected a list of processors"));
            Vec::new()
        }
    }
}

pub(crate) fn proc(value: &Value, at: &At, p: &mut Problems) -> Option<Proc> {
    let mut map = map(value, at, p)?.clone();
    let section = text(&map, "section", at, p);
    map.remove("section");
    let mut found = form(&map, at, p)?;
    found.section = section;
    Some(found)
}

/// A processor without its `section`.
fn form(map: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<Proc> {
    if map.contains_key("then") {
        return condition(map, at, p);
    }
    let when = text(map, "if", at, p);
    let mut using = None;
    let kind = if map.contains_key("switch") {
        known_keys(map, &["switch"], at, p);
        switch(&map["switch"], &at.key("switch"), p)?
    } else if map.contains_key("resource") {
        let (kind, how) = resource(map, at, p)?;
        using = how;
        kind
    } else {
        let takes_if = ["resource", "script", "branch"]
            .iter()
            .any(|k| map.contains_key(*k))
            || map.get("block").is_some_and(Value::is_string);
        if when.is_some() && !takes_if {
            let message = "`if` beside a block goes into its settings: `- <block>: {if: …}`";
            p.push(at.key("if").problem(Code::Authoring, message));
            return None;
        }
        kind(map, at, p)?
    };
    Some(Proc {
        kind,
        when,
        section: None,
        src: at.src(),
        using,
    })
}

fn kind(map: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<Kind> {
    if map.contains_key("script") {
        return script(map, at, p);
    }
    if let Some(lanes) = map.get("branch") {
        known_keys(map, &["branch", "if"], at, p);
        return branch(lanes, &at.key("branch"), p);
    }
    if crate::library_blocks::is_call(map) {
        return crate::library_blocks::call(map, at, p);
    }
    if map.len() == 1 && map.get("formula").is_some_and(calls_a_set) {
        return formula_set(&map["formula"], &at.key("formula"), p);
    }
    if map.len() != 1 {
        let keys: Vec<&str> = map.keys().map(String::as_str).collect();
        let message = format!(
            "expected one processor like `resource: …` or `<block>: {{…}}`, found keys [{}]",
            keys.join(", ")
        );
        p.push(at.problem(Code::Authoring, message));
        return None;
    }
    let (block, body) = map.iter().next()?;
    Some(Kind::Block {
        block: block.clone(),
        body: body.clone(),
        library: None,
    })
}

/// `resource: label`, `resource: label@version` or `resource: {use:
/// label, prefix, bind}`.
fn resource(
    map: &Map<String, Value>,
    at: &At,
    p: &mut Problems,
) -> Option<(Kind, Option<crate::resource_use::Use>)> {
    known_keys(map, &["resource", "if"], at, p);
    let (reference, using) = match &map["resource"] {
        Value::Object(call) => {
            let (reference, how) = crate::resource_use::parse(call, &at.key("resource"), p)?;
            (reference, Some(how))
        }
        Value::String(reference) => (reference.clone(), None),
        _ => {
            let message = "resource: expected `label`, `label@version` or `{use: label, …}`";
            p.push(at.key("resource").problem(Code::Authoring, message));
            return None;
        }
    };
    let (label, version) = match reference.split_once('@') {
        Some((label, version)) => (label.to_owned(), Some(version.to_owned())),
        None => (reference, None),
    };
    Some((Kind::Resource { label, version }, using))
}

/// True for `formula: <set>` and `formula: {set: <set>, …}`, the call of a
/// set of the library; false for the `formula` block itself (its `set` a
/// mapping or list).
fn calls_a_set(call: &Value) -> bool {
    call.is_string() || call.get("set").is_some_and(Value::is_string)
}

/// `formula: <set>` or `formula: {set: <set>, name, bind: {read: instead}, if}`.
fn formula_set(call: &Value, at: &At, p: &mut Problems) -> Option<Kind> {
    let mut settings = call.as_object().cloned().unwrap_or_default();
    let set = match settings.remove("set") {
        Some(Value::String(set)) => set,
        _ => call.as_str()?.to_owned(),
    };
    known_keys(&settings, &["name", "bind", "bindOptional", "if"], at, p);
    if settings.contains_key("name") && text(&settings, "name", at, p).is_none() {
        return None;
    }
    let texts = |v: &Map<String, Value>| v.values().all(Value::is_string);
    if (settings.get("bind")).is_some_and(|b| !b.as_object().is_some_and(texts)) {
        let message = "bind: expected a mapping of step names, `{read: instead}`";
        p.push(at.key("bind").problem(Code::Authoring, message));
        return None;
    }
    Some(Kind::FormulaSet { set, settings })
}

/// `script: path.rhai` (with `name` beside it) or `script: {file, name, …}`.
fn script(map: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<Kind> {
    known_keys(map, &["script", "if", "name"], at, p);
    let mut name = text(map, "name", at, p);
    let (file, extra) = match &map["script"] {
        Value::String(file) => (file.clone(), Map::new()),
        Value::Object(settings) => {
            let inner = at.key("script");
            let Some(file) = text(settings, "file", &inner, p) else {
                p.push(inner.problem(Code::Authoring, "script: expected `file`"));
                return None;
            };
            name = name.or_else(|| text(settings, "name", &inner, p));
            let extra = (settings.iter())
                .filter(|(k, _)| !matches!(k.as_str(), "file" | "name"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            (file, extra)
        }
        _ => {
            p.push(
                at.key("script")
                    .problem(Code::Authoring, "script: expected a file or settings"),
            );
            return None;
        }
    };
    Some(Kind::Script { file, name, extra })
}

/// Lanes: each a list of processors, or one processor.
fn branch(value: &Value, at: &At, p: &mut Problems) -> Option<Kind> {
    let Value::Array(lanes) = value else {
        p.push(at.problem(Code::Authoring, "branch: expected a list of lanes"));
        return None;
    };
    let lanes = (lanes.iter().enumerate())
        .map(|(i, lane)| match lane {
            Value::Array(_) => procs(Some(lane), &at.index(i), p),
            _ => proc(lane, &at.index(i), p).into_iter().collect(),
        })
        .collect();
    Some(Kind::Branch(lanes))
}

fn condition(map: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<Proc> {
    known_keys(map, &["if", "then", "else"], at, p);
    let Some(when) = text(map, "if", at, p) else {
        p.push(at.problem(Code::Authoring, "a condition needs `if` with `then`"));
        return None;
    };
    let then = procs(map.get("then"), &at.key("then"), p);
    let otherwise = procs(map.get("else"), &at.key("else"), p);
    Some(Proc {
        kind: Kind::If {
            when,
            then,
            otherwise,
        },
        when: None,
        section: None,
        src: at.src(),
        using: None,
    })
}

/// `switch: [{check: …, processors: […]}, …, {processors: […]}]`.
fn switch(value: &Value, at: &At, p: &mut Problems) -> Option<Kind> {
    let Value::Array(items) = value else {
        p.push(at.problem(Code::Authoring, "switch: expected a list of cases"));
        return None;
    };
    let mut cases = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let at = at.index(i);
        let Some(case) = map(item, &at, p) else {
            continue;
        };
        known_keys(case, &["check", "processors"], &at, p);
        cases.push(Case {
            check: text(case, "check", &at, p),
            procs: procs(case.get("processors"), &at.key("processors"), p),
        });
    }
    Some(Kind::Switch(cases))
}
