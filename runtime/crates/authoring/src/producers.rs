//! Where the value of a step comes from, as far as a profile step needs it:
//! the steps of a stream (or of a block of the solution) by name, and for a
//! script step what its script (with the modules it imports) says about
//! profile types — `profile: "card"` written as text, `profile: <expr>`
//! chosen at run time with what flows into it, and every text literal
//! (candidates).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use serde_json::Value;

use crate::compile::Parsed;
use crate::procs::{Kind, Proc};

/// What produces the value of a step name.
pub(crate) enum Producer {
    /// A script step: the script file.
    Script(String),
    /// `profile_pending_take`: the held contributions it takes from a store.
    Take(String),
    /// `data`: a JSON file of the bundle.
    Data(String),
    /// Any other block.
    Other(String),
}

/// What a script and the modules it imports say about profile types.
#[derive(Default)]
pub(crate) struct Scan {
    /// The script file and the modules it imports.
    pub files: Vec<String>,
    /// Types written as text after `profile:`.
    pub named: Vec<String>,
    /// `profile:` followed by anything but text.
    pub dynamic: bool,
    /// Every text literal.
    pub texts: BTreeSet<String>,
    /// Table aliases (`let tb = nodes.tables;`) by name.
    pub aliases: crate::script_flow::Aliases,
    /// What flows into `profile: <expr>`.
    pub flow: crate::script_flow::Flow,
    /// The fields of steps the files that choose a type read (all files
    /// when none does): (step, field).
    pub reads: BTreeSet<(String, String)>,
}

/// What every profile step of one solution resolves against.
pub(crate) struct Known<'a> {
    pub parsed: &'a Parsed,
    /// `kind: Script` documents: name → file.
    scripts: BTreeMap<String, String>,
    /// The documents of today's form among the solution's YAML files.
    pub documents: Vec<Value>,
    /// The profile steps inside each block of the solution.
    pub blocks: OnceCell<crate::profiles::Blocks>,
    scans: RefCell<BTreeMap<String, Rc<Scan>>>,
    schemas: RefCell<BTreeMap<String, Rc<Value>>>,
    /// Bundle JSON files read for their profile types, by path.
    pub tables: RefCell<BTreeMap<String, Option<Rc<Value>>>>,
    /// The types held per store (`profile_pending_add`).
    pub held: RefCell<BTreeMap<String, Rc<crate::held::Held>>>,
    /// Held types are being found (no take inside counts again).
    pub busy: Cell<bool>,
}

/// Step name → what produces it.
pub(crate) type Scope = BTreeMap<String, Producer>;

impl<'a> Known<'a> {
    pub fn new(parsed: &'a Parsed) -> Self {
        let mut scripts = BTreeMap::new();
        let documents = crate::overview::documents(parsed);
        for doc in &documents {
            let name = doc.pointer("/metadata/name").and_then(Value::as_str);
            let file = doc.pointer("/spec/file").and_then(Value::as_str);
            if let (Some("Script"), Some(name), Some(file)) =
                (doc.get("kind").and_then(Value::as_str), name, file)
            {
                scripts.insert(name.to_owned(), file.to_owned());
            }
        }
        for module in &parsed.library.modules {
            (scripts.entry(module.name.clone())).or_insert_with(|| module.file.clone());
        }
        Self {
            parsed,
            scripts,
            documents,
            blocks: OnceCell::new(),
            scans: RefCell::default(),
            schemas: RefCell::default(),
            tables: RefCell::default(),
            held: RefCell::default(),
            busy: Cell::new(false),
        }
    }

    /// The profile types of a schema file (its top-level keys).
    pub fn types(&self, schema: &str) -> Rc<Vec<String>> {
        let value = self.schema(schema);
        Rc::new(
            value
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .cloned()
                .collect(),
        )
    }

    /// The content of a schema file (its includes expanded), `null` when
    /// it cannot be read.
    pub fn schema(&self, schema: &str) -> Rc<Value> {
        let mut cache = self.schemas.borrow_mut();
        let found = cache.entry(schema.to_owned()).or_insert_with(|| {
            let text = self.data(schema).unwrap_or_default();
            Rc::new(decyra_model::data_file::parse(schema, &text).unwrap_or(Value::Null))
        });
        Rc::clone(found)
    }

    /// The text of data file `file` as the bundle ships it: expanded when
    /// it includes others, else as written.
    pub fn data(&self, file: &str) -> Option<String> {
        let expanded = self.parsed.tree.expanded.get(file).cloned();
        expanded.or_else(|| std::fs::read_to_string(self.parsed.root.join(file)).ok())
    }

    /// What `file` and the modules it imports say about profile types.
    pub fn scan(&self, file: &str) -> Rc<Scan> {
        if let Some(found) = self.scans.borrow().get(file) {
            return Rc::clone(found);
        }
        let mut scan = Scan::default();
        let mut todo = vec![file.to_owned()];
        let mut all = Vec::new();
        while let Some(next) = todo.pop() {
            if scan.files.contains(&next) {
                continue;
            }
            let text = std::fs::read_to_string(self.parsed.root.join(&next)).unwrap_or_default();
            let toks = crate::script_scan::tokens(&text);
            let imports = crate::script_scan::scan(&toks, &mut scan);
            scan.files.push(next);
            all.push(toks);
            todo.extend(imports.iter().filter_map(|m| self.scripts.get(m)).cloned());
        }
        // The table fields of the files that choose a type, else of all.
        let flows: Vec<_> = (all.iter())
            .map(|toks| crate::script_flow::of_sites(toks, &scan.aliases))
            .collect();
        let any = flows.iter().any(Option::is_some);
        for (toks, flow) in all.iter().zip(flows) {
            if flow.is_some() || !any {
                crate::script_flow::table_reads(toks, &scan.aliases, &mut scan.reads);
            }
            scan.flow.add(flow.unwrap_or_default());
        }
        let scan = Rc::new(scan);
        (self.scans.borrow_mut()).insert(file.to_owned(), Rc::clone(&scan));
        scan
    }

    /// The steps of a list of processors by name, through the resources
    /// they call.
    pub fn of_procs(&self, list: &[Proc], scope: &mut Scope, trail: &mut Vec<String>) {
        for proc in list {
            match &proc.kind {
                Kind::Script { file, name, .. } => {
                    let stem = file
                        .rsplit('/')
                        .next()
                        .unwrap_or(file)
                        .trim_end_matches(".rhai");
                    let name = name.clone().unwrap_or_else(|| stem.to_owned());
                    scope.insert(name, Producer::Script(file.clone()));
                }
                Kind::Block { block, body, .. } => self.of_block(block, body, scope),
                Kind::Resource { label, version } => {
                    let Ok(found) = self.parsed.library.find(label, version.as_deref()) else {
                        continue;
                    };
                    if !trail.contains(&found.key()) {
                        trail.push(found.key());
                        self.of_procs(&found.procs, scope, trail);
                        trail.pop();
                    }
                }
                Kind::Branch(lanes) => lanes.iter().for_each(|l| self.of_procs(l, scope, trail)),
                Kind::If {
                    then, otherwise, ..
                } => {
                    self.of_procs(then, scope, trail);
                    self.of_procs(otherwise, scope, trail);
                }
                Kind::Switch(cases) => cases
                    .iter()
                    .for_each(|c| self.of_procs(&c.procs, scope, trail)),
                Kind::FormulaSet { set, settings } => {
                    let name = settings.get("name").and_then(Value::as_str);
                    let name = name.unwrap_or(set).to_owned();
                    scope.insert(name, Producer::Other("formula".into()));
                }
            }
        }
    }

    /// A step of today's form or of the processor form: `- block: {name, …}`.
    fn of_block(&self, block: &str, body: &Value, scope: &mut Scope) {
        let base = block.split('@').next().unwrap_or_default();
        let name = match body {
            Value::String(name) => Some(name.as_str()),
            _ => body.get("name").and_then(Value::as_str),
        };
        scope.insert(name.unwrap_or(base).to_owned(), self.producer(base, body));
    }

    fn producer(&self, base: &str, body: &Value) -> Producer {
        let script =
            (body.get("scriptRef").and_then(Value::as_str)).and_then(|r| self.scripts.get(r));
        let text = |key: &str| body.get(key).and_then(Value::as_str).map(str::to_owned);
        match (base, script) {
            ("rhai", Some(file)) => Producer::Script(file.clone()),
            ("profile_pending_take", _) => {
                Producer::Take(text("datasourceRef").unwrap_or_default())
            }
            ("data", _) if text("file").is_some() => {
                Producer::Data(text("file").unwrap_or_default())
            }
            _ => Producer::Other(base.to_owned()),
        }
    }

    /// The nodes of a document of today's form (`{id, type, …}`) and its
    /// steps (`{<block>: {name, …}}`) by name.
    pub fn of_document(&self, value: &Value, scope: &mut Scope) {
        match value {
            Value::Object(map) => {
                let id = map.get("id").and_then(Value::as_str);
                if let (Some(id), Some(kind)) = (id, map.get("type").and_then(Value::as_str)) {
                    scope.insert(id.to_owned(), self.producer(kind, value));
                } else if let [(block, body)] = map.iter().collect::<Vec<_>>().as_slice()
                    && body.get("name").is_some()
                {
                    self.of_block(block, body, scope);
                }
                map.values().for_each(|v| self.of_document(v, scope));
            }
            Value::Array(items) => items.iter().for_each(|v| self.of_document(v, scope)),
            _ => {}
        }
    }
}
