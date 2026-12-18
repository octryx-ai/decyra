//! A set's entries expanded at load: `each` templates, `if` groups and
//! `scope`s. A group becomes the conditional entries a set compiles anyway
//! (`x: IF(g, new, x)`, an `if` without a copy): its condition is evaluated
//! once into a hidden name (`if__1`), each entry of `then` assigns under it,
//! each `elif` case under its own condition when no earlier one held, each of
//! `else` when none held. A scope's local names carry its name
//! (`x` in scope `u15` is `x_u15`); `exitIf` skips the rest of the scope.
//! Conditions and locals are no outputs unless named.

use std::collections::{BTreeMap, BTreeSet};

pub(super) mod auto;
mod blocks;
mod call;
mod flow;
mod loops;

use super::{Bindings, Blocks, Files, Item, SetDef, fill};
use crate::set::Entry;
use crate::typed::TypeDef;
use blocks::{group, scope};
use flow::{constant, exit, repeat, stop};

/// The entries in the order they run, with the types of the scopes' locals
/// and the names that are no outputs.
pub struct Expanded {
    pub entries: Vec<Entry>,
    /// List form: in order.
    pub ordered: bool,
    pub types: BTreeMap<String, TypeDef>,
    pub hidden: BTreeSet<String>,
    /// Per entry the number of the written entry it comes from (from 1,
    /// counted as the authoring side counts: a condition, an entry, a
    /// whole `block` entry are one each), for messages.
    pub origins: Vec<usize>,
    /// A scope's local name (`x_u15`) → the name written in the scope (`x`).
    pub locals: BTreeMap<String, String>,
    /// Per scope with `local: auto`, the names it made local by itself.
    pub auto: Vec<(String, Vec<String>)>,
    /// The types block results bring for the names they are bound to.
    pub derived: BTreeMap<String, serde_json::Value>,
}

/// Where an entry stands: the condition of its innermost group, the
/// `alive` names of the scopes around it with an `exitIf`, the local names.
#[derive(Clone, Default)]
pub(super) struct Frame {
    cond: Option<String>,
    alive: Vec<String>,
    exit: Option<String>,
    rename: BTreeMap<String, String>,
    /// Inside a `loop`: its hidden names (`skip` and `stop` set them).
    looping: Option<loops::Ids>,
}

impl Frame {
    /// The condition an entry here runs under, if any.
    pub(super) fn guard(&self) -> Option<String> {
        let parts: Vec<&String> = self.cond.iter().chain(&self.alive).collect();
        match parts.as_slice() {
            [] => None,
            [one] => Some((*one).clone()),
            many => Some(format!("AND({})", join(many))),
        }
    }

    /// `text` with the local names renamed (unchanged when it does not
    /// parse: the set reports the error).
    pub(super) fn text(&self, text: &str, bound: &Bindings) -> Result<String, String> {
        let text = fill(text, bound)?;
        if self.rename.is_empty() {
            return Ok(text);
        }
        let Ok(expr) = crate::parser::parse(&text) else {
            return Ok(text);
        };
        let mut chars: Vec<char> = text.chars().collect();
        let mut at = crate::names::free_at(&expr);
        at.sort_by_key(|(_, col)| std::cmp::Reverse(*col));
        for (name, col) in at {
            if let Some(to) = self.rename.get(&name) {
                let start = col - 1;
                chars.splice(start..start + name.chars().count(), to.chars());
            }
        }
        Ok(chars.into_iter().collect())
    }
}

fn join(parts: &[&String]) -> String {
    (parts.iter().map(|p| p.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) struct Out<'f> {
    x: Expanded,
    files: Files<'f>,
    blocks: Blocks<'f>,
    n: usize,
    /// The number of the written entry being expanded.
    written: usize,
    /// Inside a `block` entry: its entries share one number.
    held: bool,
    /// Names assigned outside the renaming of a scope.
    plain: BTreeSet<String>,
    /// Every name assigned so far, also by entries a `loop` took into its body.
    known: BTreeSet<String>,
    /// For `local: auto`: where each name is mentioned (`auto.rs`).
    mentions: auto::Mentions,
}

impl Out<'_> {
    /// A new hidden name (`if__3`).
    pub(super) fn hidden(&mut self, kind: &str) -> String {
        self.n += 1;
        let name = format!("{kind}__{}", self.n);
        self.x.hidden.insert(name.clone());
        name
    }

    pub(super) fn push(&mut self, name: String, formula: String) {
        self.record(Entry::Assign { name, formula });
    }

    fn record(&mut self, entry: Entry) {
        if let Entry::Assign { name, .. } = &entry {
            self.known.insert(name.clone());
        }
        if !self.held {
            self.written += 1;
        }
        self.x.origins.push(self.written);
        self.x.entries.push(entry);
    }
}

pub(super) fn expand(
    set: &SetDef,
    files: Files<'_>,
    blocks: Blocks<'_>,
    outputs: &[String],
) -> Result<Expanded, String> {
    let ordered = matches!(set, SetDef::List(_));
    let x = Expanded {
        entries: Vec::new(),
        ordered,
        types: BTreeMap::new(),
        hidden: BTreeSet::new(),
        origins: Vec::new(),
        locals: BTreeMap::new(),
        auto: Vec::new(),
        derived: BTreeMap::new(),
    };
    let mut out = Out {
        x,
        files,
        blocks,
        n: 0,
        written: 0,
        held: false,
        plain: BTreeSet::new(),
        known: BTreeSet::new(),
        mentions: auto::Mentions::of(set, outputs),
    };
    def(set, &Frame::default(), &[], &mut out)?;
    if let Some(both) = out.plain.iter().find(|n| out.x.hidden.contains(*n)) {
        return Err(format!(
            "formula set: '{both}' is assigned as a name of the set and is a scope's local name"
        ));
    }
    let reserved = (out.x.entries.iter()).find_map(|e| match e {
        Entry::Assign { name, .. } if is_reserved(name) && !out.x.hidden.contains(name) => {
            Some(name)
        }
        _ => None,
    });
    if let Some(name) = reserved {
        return Err(format!(
            "formula set: '{name}' is a reserved name (a group's condition)"
        ));
    }
    Ok(out.x)
}

fn is_reserved(name: &str) -> bool {
    ["if__", "else__", "alive__", "loop__"].iter().any(|k| {
        name.strip_prefix(k)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

pub(super) fn def(
    set: &SetDef,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    match set {
        SetDef::Map(map) => {
            for (key, item) in map {
                if matches!(key.as_str(), "scope" | "exitIf") {
                    return Err(format!("formula set: `{key}` needs the list form"));
                }
                entry(key, item, frame, bound, out)?;
            }
            Ok(())
        }
        SetDef::List(list) => items(list, frame, bound, out),
    }
}

pub(super) fn items(
    list: &[BTreeMap<String, Item>],
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    for map in list {
        if ["then", "elif", "else"]
            .iter()
            .any(|k| map.contains_key(*k))
        {
            group(map, frame, bound, out)?;
            continue;
        }
        if map.contains_key("block") {
            call::call(map, frame, bound, out)?;
            continue;
        }
        let mut one = map.iter();
        match (one.next(), one.next()) {
            (Some((key, item)), None) => entry(key, item, frame, bound, out)?,
            _ => {
                return Err("formula set: each list entry is one `name: formula`".into());
            }
        }
    }
    Ok(())
}

fn entry(
    key: &str,
    item: &Item,
    frame: &Frame,
    bound: &Bindings,
    out: &mut Out<'_>,
) -> Result<(), String> {
    match (key, item) {
        ("each", Item::Each(each)) => repeat(each, frame, bound, out),
        ("each", Item::Templates(list)) => {
            (list.iter()).try_for_each(|each| repeat(each, frame, bound, out))
        }
        ("scope", Item::Scope(def)) => scope(def, frame, bound, out),
        ("loop", Item::Loop(def)) => loops::expand(def, frame, bound, out),
        ("skip" | "stop", Item::Formula(w)) => loops::control(key, w, frame, bound, out),
        ("stopIf", Item::Formula(written)) => stop(written, frame, bound, out),
        ("exitIf", Item::Formula(written)) => exit(written, frame, bound, out),
        ("if", Item::Formula(_)) => Err("formula set: an `if` entry needs `then`".into()),
        (name, Item::Cases(cases)) => {
            entry(name, &Item::Formula(cases.formula()?), frame, bound, out)
        }
        (name, Item::Formula(text)) => {
            let name = target(&fill(name, bound)?, frame, out);
            assign(name, frame.text(text, bound)?, frame, out);
            Ok(())
        }
        (name, Item::Number(_) | Item::Bool(_) | Item::Names(_))
            if constant(item, bound).is_some() =>
        {
            let name = target(&fill(name, bound)?, frame, out);
            assign(name, constant(item, bound).unwrap_or_default(), frame, out);
            Ok(())
        }
        (name, _) => Err(format!("formula set: '{name}' needs a formula")),
    }
}

/// The set's name of `name` written here: a scope's local name carries
/// the scope's.
pub(super) fn target(name: &str, frame: &Frame, out: &mut Out<'_>) -> String {
    if let Some(local) = frame.rename.get(name) {
        if !out.x.hidden.contains(local) {
            out.plain.insert(local.clone());
        }
        local.clone()
    } else {
        out.plain.insert(name.to_owned());
        name.to_owned()
    }
}

/// `name: formula` (both as the set has them), under the frame's guard.
pub(super) fn assign(name: String, formula: String, frame: &Frame, out: &mut Out<'_>) {
    let formula = match frame.guard() {
        Some(g) => format!("IF({g}, {formula}, {name})"),
        None => formula,
    };
    out.push(name, formula);
}
