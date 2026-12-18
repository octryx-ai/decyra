//! `local: auto` of a scope: every name the scope assigns that nothing
//! outside the scopes holding it as their own mentions. A scope holds a
//! name as its own when it lists it (`local`, `types`) or, with `auto`,
//! assigns it; so two scopes may each have their own `i`, but a name read
//! by any other entry, by a scope that does not hold it, or named in
//! `outputs` stays a name of the set. Decided from the written set before
//! it is expanded: an entry's name, the free names of its formula (`LET`
//! and `LAMBDA` names are none; a text that does not parse counts by its
//! words), a block entry's `as`, `into`, `row` and `rows` names, and the
//! names an `each` with rows written in place builds. Structural keys
//! (`loop`, `if`, `with`, …) and a block's own name are no mentions.

use std::collections::{BTreeMap, BTreeSet};

use super::super::{Bindings, Each, Item, Rows, Scope, SetDef, fill};

mod assigned;

use assigned::assigned_in;
pub(in crate::config) use assigned::written;

/// Where each word stands (the scopes around each mention) and which
/// scopes hold each name as their own.
#[derive(Default)]
pub(super) struct Mentions {
    at: BTreeMap<String, Vec<Vec<String>>>,
    held: BTreeMap<String, BTreeSet<String>>,
}

/// Keys that are no names.
const KEYS: [&str; 18] = [
    "if", "then", "elif", "else", "each", "scope", "loop", "skip", "stop", "stopIf", "exitIf",
    "block", "with", "into", "as", "spread", "rows", "row",
];

impl Mentions {
    pub(super) fn of(set: &SetDef, outputs: &[String]) -> Self {
        let mut m = Self::default();
        m.def(set, &mut Vec::new(), &[]);
        for o in outputs {
            m.word(o, &[]);
        }
        m
    }

    fn def(&mut self, set: &SetDef, stack: &mut Vec<String>, bound: &Bindings) {
        match set {
            SetDef::List(list) => list.iter().for_each(|map| self.entries(map, stack, bound)),
            SetDef::Map(map) => self.entries(map, stack, bound),
        }
    }

    fn items(
        &mut self,
        list: &[BTreeMap<String, Item>],
        stack: &mut Vec<String>,
        bound: &Bindings,
    ) {
        for map in list {
            self.entries(map, stack, bound);
        }
    }

    fn entries(&mut self, map: &BTreeMap<String, Item>, stack: &mut Vec<String>, bound: &Bindings) {
        if map.contains_key("block") {
            self.block(map, stack, bound);
            return;
        }
        for (key, item) in map {
            let named = matches!(item, Item::Formula(_) | Item::Number(_) | Item::Bool(_));
            if named || !KEYS.contains(&key.as_str()) {
                let key = fill(key, bound).unwrap_or_else(|_| key.clone());
                self.words(&key, stack);
            }
            self.item(item, stack, bound);
        }
    }

    /// A block entry: the set names it assigns (`as`, `into`, `row`,
    /// `rows`) and the formulas of `with`.
    fn block(&mut self, map: &BTreeMap<String, Item>, stack: &[String], bound: &Bindings) {
        for (key, item) in map {
            match (key.as_str(), item) {
                ("as", Item::Formula(name)) => self.words(name, stack),
                ("into" | "row", Item::Names(names)) => {
                    for n in names.keys() {
                        self.words(n, stack);
                    }
                }
                ("rows", Item::Rows(rows)) => {
                    for n in rows.keys() {
                        self.words(n, stack);
                    }
                }
                ("with", Item::Names(names)) => {
                    for f in names.values() {
                        self.formula(&fill(f, bound).unwrap_or_else(|_| f.clone()), stack);
                    }
                }
                _ => {}
            }
        }
    }

    fn item(&mut self, item: &Item, stack: &mut Vec<String>, bound: &Bindings) {
        match item {
            Item::Cases(cases) => {
                if let Ok(text) = cases.formula() {
                    self.formula(&fill(&text, bound).unwrap_or(text), stack);
                }
            }
            Item::Formula(text) => {
                self.formula(&fill(text, bound).unwrap_or_else(|_| text.clone()), stack);
            }
            Item::Number(_) | Item::Bool(_) | Item::Names(_) | Item::Results(_) | Item::Rows(_) => {
            }
            Item::Scope(scope) => self.scope(scope, stack, bound),
            Item::Loop(l) => {
                for text in [&l.times, &l.rows, &l.over].into_iter().flatten() {
                    self.formula(text, stack);
                }
                for name in [&l.name, &l.index].into_iter().flatten() {
                    self.words(name, stack);
                }
                self.items(&l.set, stack, bound);
            }
            Item::Entries(list) => self.items(list, stack, bound),
            Item::Each(each) => self.each(each, stack, bound),
            Item::Templates(list) => list.iter().for_each(|each| self.each(each, stack, bound)),
        }
    }

    /// A scope: the names it holds, then its words with it around them.
    fn scope(&mut self, scope: &Scope, stack: &mut Vec<String>, bound: &Bindings) {
        for name in own(scope) {
            self.held
                .entry(name)
                .or_default()
                .insert(scope.name.clone());
        }
        stack.push(scope.name.clone());
        self.items(&scope.set, stack, bound);
        for (from, to) in &scope.bind {
            self.words(from, stack);
            self.words(to, stack);
        }
        stack.pop();
    }

    /// An `each` template: with rows written in place, its entries as each
    /// row fills them; else the words they are written with.
    fn each(&mut self, each: &Each, stack: &mut Vec<String>, bound: &Bindings) {
        match &each.rows {
            Rows::List(rows) => {
                for row in rows {
                    let mut inner = bound.to_vec();
                    inner.push((each.var.clone(), row.clone()));
                    self.def(&each.set, stack, &inner);
                }
            }
            Rows::File(_) | Rows::Map(_) => self.def(&each.set, stack, bound),
        }
    }

    /// The free names of a formula; its words when it does not parse.
    fn formula(&mut self, text: &str, stack: &[String]) {
        match crate::parser::parse(text) {
            Ok(expr) => crate::names::free(&expr)
                .iter()
                .for_each(|n| self.word(n, stack)),
            Err(_) => self.words(text, stack),
        }
    }

    fn words(&mut self, text: &str, stack: &[String]) {
        let mut word = String::new();
        for c in text.chars().chain([' ']) {
            if c.is_alphanumeric() || c == '_' {
                word.push(c);
            } else if !word.is_empty() {
                let w = std::mem::take(&mut word);
                self.word(&w, stack);
            }
        }
    }

    fn word(&mut self, word: &str, stack: &[String]) {
        self.at
            .entry(word.to_owned())
            .or_default()
            .push(stack.to_vec());
    }

    /// Whether every mention of `word` stands inside a scope holding it.
    fn covered(&self, word: &str) -> bool {
        let held = self.held.get(word);
        self.at.get(word).is_some_and(|at| {
            at.iter()
                .all(|stack| stack.iter().any(|s| held.is_some_and(|h| h.contains(s))))
        })
    }
}

/// The names `local: auto` makes local in `scope`, kept for the
/// `auto-local` notes.
pub(super) fn decide(scope: &Scope, out: &mut super::Out<'_>) -> Vec<String> {
    let auto = locals(scope, &out.mentions);
    if scope.local.iter().any(|n| n == "auto") {
        out.x.auto.push((scope.name.clone(), auto.clone()));
    }
    auto
}

/// The names `local: auto` makes local in `scope`: the names its entries
/// assign (not those of scopes inside it) that only scopes holding them
/// mention.
fn locals(scope: &Scope, mentions: &Mentions) -> Vec<String> {
    if !scope.local.iter().any(|n| n == "auto") {
        return Vec::new();
    }
    let mut assigned = BTreeSet::new();
    assigned_in(&scope.set, &[], &mut assigned);
    (assigned.into_iter())
        .filter(|name| mentions.covered(name))
        .collect()
}

/// The names a scope holds as its own: listed (`local`, `types`) and, with
/// `auto`, those it assigns.
fn own(scope: &Scope) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = (scope.types.keys().chain(&scope.local))
        .filter(|n| *n != "auto")
        .cloned()
        .collect();
    if scope.local.iter().any(|n| n == "auto") {
        assigned_in(&scope.set, &[], &mut names);
    }
    names
}
