//! What a node module may use while compiling: templates, scripts, files
//! and connections of the revision, plus typed config parsing.

use rhai::AST;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::connection::{Connection, Connections};
use crate::module::Config;
use crate::scripts::Scripts;
use crate::template::Template;

type Definitions<'a> = dyn Fn() -> Vec<(&'a str, &'a str, &'a Config)> + 'a;

pub struct CompileCx<'a> {
    definitions: Option<&'a Definitions<'a>>,
    scripts: &'a Scripts,
    connections: &'a Connections,
    script_source: &'a dyn Fn(&str) -> Option<&'a str>,
    files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    /// Every file path of the bundle, when the caller lists them.
    paths: Option<&'a dyn Fn() -> Vec<&'a str>>,
    /// Expression sources compiled for this node, for reference checks.
    sources: Vec<String>,
    /// What a block of the bundle reads and gives, by its name.
    blocks: Option<&'a BlockPorts<'a>>,
}

/// The ports of the block `name` of the bundle (`NodeType::ports`): an
/// error when there is no such block, `None` when it does not tell.
pub use decyra_values::ports::BlockPorts;

impl<'a> CompileCx<'a> {
    pub fn new(
        scripts: &'a Scripts,
        connections: &'a Connections,
        script_source: &'a dyn Fn(&str) -> Option<&'a str>,
        files: &'a dyn Fn(&str) -> Option<&'a [u8]>,
    ) -> Self {
        Self {
            scripts,
            connections,
            script_source,
            files,
            paths: None,
            definitions: None,
            sources: Vec::new(),
            blocks: None,
        }
    }

    #[must_use]
    pub fn with_definitions(self, definitions: &'a Definitions<'a>) -> Self {
        Self {
            definitions: Some(definitions),
            ..self
        }
    }

    pub fn block_definitions(&self) -> Vec<(&'a str, &'a str, &'a Config)> {
        self.definitions.map_or_else(Vec::new, |list| list())
    }

    /// Lets nodes ask what a block of the bundle reads and gives.
    #[must_use]
    pub fn with_blocks(self, blocks: &'a BlockPorts<'a>) -> Self {
        Self {
            blocks: Some(blocks),
            ..self
        }
    }

    /// What the block `name` reads and gives; an error when the caller
    /// cannot tell (no bundle around) or there is no such block.
    pub fn block_ports(&self, name: &str) -> Result<Option<crate::Ports>, String> {
        match self.blocks {
            Some(blocks) => blocks(name),
            None => Err(format!(
                "block '{name}': the blocks of the bundle are not known here"
            )),
        }
    }

    /// Lets nodes list the bundle's files (e.g. every package below a folder).
    #[must_use]
    pub fn with_paths(self, paths: &'a dyn Fn() -> Vec<&'a str>) -> Self {
        Self {
            paths: Some(paths),
            ..self
        }
    }

    /// Every file path of the bundle (as `file` takes them), sorted; empty
    /// when the caller gave no listing.
    pub fn file_paths(&self) -> Vec<&'a str> {
        let mut paths = self.paths.map_or_else(Vec::new, |list| list());
        paths.sort_unstable();
        paths.dedup();
        paths
    }

    pub fn template(&mut self, value: &Value) -> Result<Template, String> {
        Template::sources(value, &mut self.sources);
        Template::compile(self.scripts, value)
    }

    /// Compiles generated script source (e.g. a translated formula); the
    /// engine checks its node references like those of a template.
    pub fn code(&mut self, source: &str) -> Result<AST, String> {
        self.sources.push(source.to_owned());
        self.scripts.compile(source)
    }

    /// As `code`, parsed with expressions up to `depth` levels deep
    /// (`Scripts::compile_with_depth`).
    pub fn code_with_depth(&mut self, source: &str, depth: usize) -> Result<AST, String> {
        self.sources.push(source.to_owned());
        self.scripts.compile_with_depth(source, depth)
    }

    /// The expression depth of the revision's script engine.
    pub fn expr_depth(&self) -> usize {
        self.scripts.expr_depth()
    }

    /// The compiled script resource `name`.
    pub fn script(&self, name: &str) -> Result<AST, String> {
        let source =
            (self.script_source)(name).ok_or_else(|| format!("Script '{name}' does not exist"))?;
        self.scripts
            .compile(source)
            .map_err(|e| format!("script '{name}': {e}"))
    }

    /// A non-YAML text file of the bundle by relative path, e.g. a JSON definition.
    pub fn file(&self, path: &str) -> Result<&'a str, String> {
        std::str::from_utf8(self.file_bytes(path)?)
            .map_err(|_| format!("file '{path}' is not text"))
    }

    /// Any non-YAML bundle file, e.g. a binary model.
    pub fn file_bytes(&self, path: &str) -> Result<&'a [u8], String> {
        (self.files)(path).ok_or_else(|| format!("file '{path}' not found"))
    }

    pub fn connection(&self, name: &str) -> Result<&Connection, String> {
        self.connections
            .get(name)
            .ok_or_else(|| format!("Datasource '{name}' does not exist"))
    }

    /// Register a dependency from a native unit.
    pub fn reference_node(&mut self, name: &str) -> Result<(), String> {
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return Err("invalid native node reference".into());
        }
        self.sources.push(format!("nodes.{name}"));
        Ok(())
    }

    /// Return the expression sources for dependency checks.
    pub fn take_sources(&mut self) -> Vec<String> {
        std::mem::take(&mut self.sources)
    }
}

/// The JSON Schema of a config type, derived from the same type
/// `parse_config` reads, so both always agree.
pub fn schema_of<T: schemars::JsonSchema>() -> Value {
    serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null)
}

/// Parses a module config strictly, with the failing field path in the
/// error. A number or boolean field may be given as text (e.g. a filled-in
/// `${setting:…}`); the text must spell a value of the field's type.
pub fn parse_config<T: DeserializeOwned>(config: &Config) -> Result<T, String> {
    crate::typed::parse(Value::Object(config.clone()))
}
