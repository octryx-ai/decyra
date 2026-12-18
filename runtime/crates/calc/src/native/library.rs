//! Link only reachable functions. Each invocation has its own local variables.
use super::{Block, Blocks, Mode, Program, Project, calls, plan};
use serde::Deserialize;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(rename = "library")]
    _library: Option<String>,
    #[serde(rename = "version")]
    _version: Option<String>,
    unit: Option<String>,
    functions: Vec<Definition>,
}
#[derive(Deserialize)]
pub(super) struct Definition {
    name: String,
    #[serde(default)]
    params: Vec<Param>,
    #[serde(default, rename = "callerMode")]
    caller: bool,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Param {
    #[serde(rename = "type")]
    kind: Option<String>,
    name: String,
    #[serde(default)]
    optional: bool,
}

pub(super) const MAX_DEPTH: usize = 16;
pub(super) type Functions = BTreeMap<(Option<String>, String), Definition>;
pub(super) enum Body {
    Formula(Program, Vec<usize>),
    Model(String, Block, Vec<String>),
}

impl Project {
    /// Add a parsed formula library atomically. Script bodies require explicit migration.
    pub fn add_library(&mut self, file: &Value) -> Result<(), String> {
        let file = File::deserialize(file).map_err(|e| e.to_string())?;
        let mut pending = Functions::new();
        for f in file.functions {
            f.validate()?;
            let key = (file.unit.clone(), f.name.clone());
            if self.functions.contains_key(&key) || pending.contains_key(&key) {
                return Err(format!("duplicate library function '{}'", f.name));
            }
            pending.insert(key, f);
        }
        self.functions.extend(pending);
        Ok(())
    }
}
impl Definition {
    fn validate(&self) -> Result<(), String> {
        let name = &self.name;
        if name.is_empty()
            || calls::reserved(name)
            || !name.starts_with(|c: char| c.is_ascii_uppercase())
            || !name
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err(format!("invalid or reserved function '{name}'"));
        }
        if self.fields.keys().any(|key| {
            !matches!(
                key.as_str(),
                "category"
                    | "description"
                    | "blank"
                    | "examples"
                    | "tests"
                    | "returns"
                    | "formula"
                    | "block"
                    | "set"
                    | "outputs"
                    | "rhai"
                    | "numbers"
                    | "compare"
                    | "divideByZero"
                    | "maxExprDepth"
            )
        }) {
            return Err(format!("{name}: unknown function setting"));
        }
        if self.fields.contains_key("rhai") {
            return Err(format!(
                "{name}: script body requires a native implementation"
            ));
        }
        self.validate_body()
    }
    fn validate_body(&self) -> Result<(), String> {
        let name = &self.name;
        if self.fields.contains_key("outputs") && !self.fields.contains_key("set") {
            return Err(format!("{name}: outputs require a set"));
        }
        if ["formula", "set", "block"]
            .iter()
            .filter(|k| self.fields.contains_key(**k))
            .count()
            != 1
        {
            return Err(format!("{name}: expected one implementation"));
        }
        self.validate_params()
    }
    fn validate_params(&self) -> Result<(), String> {
        let name = &self.name;
        let known = |ty: &str| {
            matches!(
                ty,
                "number" | "text" | "boolean" | "record" | "matrix" | "list" | "any"
            )
        };
        if self
            .fields
            .get("returns")
            .is_some_and(|ty| !ty.as_str().is_some_and(known))
        {
            return Err(format!("{name}: unknown return type"));
        }
        let mut seen = BTreeSet::new();
        let mut optional = false;
        for p in &self.params {
            if p.name.is_empty()
                || p.kind.as_deref().is_some_and(|ty| !known(ty))
                || crate::names::reserved(&p.name).is_some()
                || !seen.insert(&p.name)
                || optional && !p.optional
            {
                return Err(format!("{name}: invalid parameter '{}'", p.name));
            }
            optional = p.optional;
        }
        if self.caller
            && ["numbers", "compare", "divideByZero"]
                .iter()
                .any(|k| self.fields.contains_key(*k))
        {
            return Err(format!("{name}: callerMode conflicts with explicit modes"));
        }
        Ok(())
    }
    fn compile(&self, link: &Linker<'_>, mode: Mode) -> Result<Body, String> {
        let params: Vec<_> = self.params.iter().map(|p| p.name.clone()).collect();
        if let Some(key) = self.fields.get("block") {
            let name = key.as_str().ok_or("expected a block name")?;
            let call = link
                .blocks
                .get(name)
                .ok_or_else(|| format!("unknown block '{name}'"))?;
            return Ok(Body::Model(name.into(), call.clone(), params));
        }
        let mut step = self.fields.clone();
        for key in [
            "category",
            "returns",
            "description",
            "blank",
            "examples",
            "tests",
        ] {
            step.remove(key);
        }
        let config = plan::configuration(&Value::Object(step))?;
        if config.set.is_some() && config.outputs.as_ref().is_none_or(Vec::is_empty) {
            return Err("a function set needs outputs".into());
        }
        let program = Program::compile_project(
            &config,
            &|_| Err("a function cannot read files".into()),
            link,
            crate::config::Blocks::Unknown,
            &params,
            self.caller.then_some(mode),
        )?;
        let slots = params
            .iter()
            .map(|p| program.layout.slot(p).ok_or("missing parameter"))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Body::Formula(program, slots))
    }
}

pub(super) struct Linker<'a> {
    pub blocks: &'a Blocks,
    definitions: BTreeMap<&'a str, &'a Definition>,
    active: RefCell<BTreeSet<String>>,
    cache: RefCell<Vec<(String, Mode, Arc<Body>)>>,
}
impl<'a> Linker<'a> {
    pub fn new(functions: &'a Functions, unit: Option<&str>, blocks: &'a Blocks) -> Self {
        let mut definitions = BTreeMap::new();
        for ((scope, name), f) in functions {
            if scope.is_none() || scope.as_deref() == unit {
                definitions.insert(name.as_str(), f);
            }
        }
        Self {
            blocks,
            definitions,
            active: RefCell::default(),
            cache: RefCell::default(),
        }
    }
    pub fn inside(&self) -> bool {
        !self.active.borrow().is_empty()
    }
    pub fn resolve(&self, name: &str, n: usize, mode: Mode) -> Result<Option<Arc<Body>>, String> {
        let Some(&f) = self.definitions.get(name) else {
            return Ok(None);
        };
        if n > f.params.len() || f.params[n..].iter().any(|p| !p.optional) {
            return Err(format!("{name}: wrong argument count {n}"));
        }
        if let Some((_, _, body)) = self
            .cache
            .borrow()
            .iter()
            .find(|(key, m, _)| *key == name && *m == mode)
        {
            return Ok(Some(body.clone()));
        }
        if self.active.borrow().len() >= MAX_DEPTH
            || !self.active.borrow_mut().insert(name.to_owned())
        {
            return Err(format!("recursive or too deep library call '{name}'"));
        }
        let result = f.compile(self, mode);
        self.active.borrow_mut().remove(name);
        let body = Arc::new(result.map_err(|e| format!("{name}: {e}"))?);
        self.cache
            .borrow_mut()
            .push((f.name.clone(), mode, body.clone()));
        Ok(Some(body))
    }
}
