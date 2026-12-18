//! `server.yaml`: what the solution runs on — stores (datasources), lists,
//! named data, models and rule sets, plugins, metric families, limits, how
//! the request port speaks HTTP, the tenant field and which streams run on
//! which role.

use std::collections::BTreeMap;

use decyra_model::Code;
use serde_json::{Map, Value};

use crate::fields::{At, Problems, is_name, known_keys, map, number, text, texts};
use crate::source::{Doc, Src};

/// A named entry of a section, with its place.
pub(crate) struct Named {
    pub name: String,
    pub value: Value,
    pub src: Src,
}

/// Milliseconds: the stream's budget, the time after the response, a step.
#[derive(Default)]
pub(crate) struct Limits {
    pub budget: Option<u64>,
    pub after_response: Option<u64>,
    pub step: Option<u64>,
}

pub(crate) struct Server {
    pub name: String,
    pub title: Option<String>,
    /// What the server is for, one sentence (display only, not compiled).
    pub task: Option<String>,
    /// Role → the streams that run there.
    pub roles: BTreeMap<String, Vec<String>>,
    pub stores: Vec<Named>,
    pub lists: Option<Named>,
    pub data: Vec<Named>,
    pub models: Vec<Named>,
    pub rules: Vec<Named>,
    pub plugins: Vec<Named>,
    pub metrics: Option<Named>,
    /// The installation settings and secrets the server takes, by name
    /// (`${setting:…}`, `${secret:…}`), with what each is for.
    pub settings: Vec<Named>,
    pub secrets: Vec<Named>,
    /// How the server scales (for people and deployment tools; not compiled).
    pub scaling: Option<Named>,
    pub limits: Limits,
    /// `http:` as written (`value`, for the overview) and its `Listener` spec.
    pub http: Option<(Named, Value)>,
    pub tenant_field: Option<String>,
    /// Folders whose files join the solution (`shared:`), as written.
    pub shared: Vec<(String, Src)>,
    pub src: Src,
}

impl Server {
    pub fn data_file(&self, name: &str) -> Option<&str> {
        let found = self.data.iter().find(|d| d.name == name)?;
        found.value.as_str()
    }

    /// A store written as the name of a shared store (`stores: {state:
    /// state}`) takes that store of the library; its place becomes the
    /// library's, where its settings are.
    pub fn share_stores(&mut self, shared: &[Named], p: &mut Problems) {
        for store in &mut self.stores {
            let Value::String(name) = &store.value else {
                continue;
            };
            if let Some(found) = shared.iter().find(|s| s.name == *name) {
                store.value = found.value.clone();
                store.src = found.src.clone();
            } else {
                let message = format!(
                    "store '{}' names the shared store '{name}', which no library declares (stores:)",
                    store.name
                );
                p.push(store.src.problem(Code::MissingRef, message));
            }
        }
    }

    pub fn rule_set(&self, name: &str) -> Option<&Map<String, Value>> {
        self.rules
            .iter()
            .find(|r| r.name == name)?
            .value
            .as_object()
    }
}

pub(crate) fn parse(doc: &Doc, p: &mut Problems) -> Option<Server> {
    let at = At::root(doc);
    let root = map(&doc.value, &at, p)?;
    known_keys(root, &crate::reference::SERVER.names(), &at, p);
    let Some(name) = text(root, "server", &at, p).filter(|n| is_name(n)) else {
        let message = "server: expected a name of a-z, 0-9, '-', '_' (1-63 characters)";
        p.push(at.problem(Code::Authoring, message));
        return None;
    };
    let named = |key: &str, p: &mut Problems| named(root, key, &at, p);
    let single = |key: &str| {
        (root.get(key)).map(|value| Named {
            name: name.clone(),
            value: value.clone(),
            src: at.key(key).src(),
        })
    };
    Some(Server {
        title: text(root, "title", &at, p),
        task: text(root, "task", &at, p),
        roles: roles(root, &at, p),
        stores: named("stores", p),
        lists: single("lists"),
        data: named("data", p),
        models: named("models", p),
        rules: named("rules", p),
        plugins: named("plugins", p),
        metrics: single("metrics"),
        settings: named("settings", p),
        secrets: named("secrets", p),
        scaling: single("scaling"),
        limits: limits(root, &at, p),
        http: single("http").and_then(|http| {
            let spec = crate::listener::spec(&http.value, &at.key("http"), p)?;
            Some((http, spec))
        }),
        tenant_field: tenant_field(root, &at, p),
        shared: shared(root, &at, p),
        src: at.src(),
        name,
    })
}

/// The entries of a mapping section by name.
fn named(root: &Map<String, Value>, key: &str, at: &At, p: &mut Problems) -> Vec<Named> {
    let Some(value) = root.get(key) else {
        return Vec::new();
    };
    let at = at.key(key);
    let Some(entries) = map(value, &at, p) else {
        return Vec::new();
    };
    (entries.iter())
        .map(|(name, value)| Named {
            name: name.clone(),
            value: value.clone(),
            src: at.key(name).src(),
        })
        .collect()
}

fn roles(root: &Map<String, Value>, at: &At, p: &mut Problems) -> BTreeMap<String, Vec<String>> {
    let Some(value) = root.get("roles") else {
        return BTreeMap::new();
    };
    let at = at.key("roles");
    let Some(entries) = map(value, &at, p) else {
        return BTreeMap::new();
    };
    let names: Vec<String> = entries.keys().cloned().collect();
    (names.into_iter())
        .filter_map(|role| Some((role.clone(), texts(entries, &role, &at, p)?)))
        .collect()
}

fn limits(root: &Map<String, Value>, at: &At, p: &mut Problems) -> Limits {
    let at = at.key("limits");
    let Some(limits) = root.get("limits").and_then(|v| map(v, &at, p)) else {
        return Limits::default();
    };
    known_keys(limits, &crate::reference::LIMITS.names(), &at, p);
    Limits {
        budget: number(limits, "budget_ms", &at, p),
        after_response: number(limits, "after_response_ms", &at, p),
        step: number(limits, "step_ms", &at, p),
    }
}

fn tenant_field(root: &Map<String, Value>, at: &At, p: &mut Problems) -> Option<String> {
    let at = at.key("tenants");
    let tenants = map(root.get("tenants")?, &at, p)?;
    known_keys(tenants, &crate::reference::TENANTS.names(), &at, p);
    text(tenants, "field", &at, p)
}

/// `shared: [<folder>, …]`, relative to the solution.
fn shared(root: &Map<String, Value>, at: &At, p: &mut Problems) -> Vec<(String, Src)> {
    let Some(dirs) = texts(root, "shared", at, p) else {
        return Vec::new();
    };
    let at = at.key("shared");
    (dirs.into_iter().enumerate())
        .map(|(i, dir)| (dir, at.index(i).src()))
        .collect()
}
