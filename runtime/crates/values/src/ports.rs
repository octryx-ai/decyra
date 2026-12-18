//! What a block reads and gives, by name. A block whose configuration tells
//! (a model: classifiers, filters, rules) lists the fields it reads from its
//! input and the fields of its result, so a caller can bind them to its own
//! names instead of writing every field out.

/// The fields a block reads from its input (paths into the input record)
/// and the fields of its result.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ports {
    /// Each a path into the input: `["amount"]`, or `["rows", "history"]`
    /// for a field of a record in the input.
    pub inputs: Vec<Vec<String>>,
    /// The fields of the result.
    pub outputs: Vec<String>,
    /// For a result that is itself a record: its fields, in order (e.g.
    /// one degree per term).
    pub fields: std::collections::BTreeMap<String, Vec<String>>,
    /// For a result that is a list of records: the fields of an item, a
    /// field of a record in the item with dots (`data.id`).
    pub items: std::collections::BTreeMap<String, Vec<String>>,
    /// The type of a result, as a set declares one (`{type: int, min, …}`),
    /// where the model says it: a set binding the result by name takes it.
    pub types: std::collections::BTreeMap<String, serde_json::Value>,
    /// For a record result: the type every field has, where the model says
    /// it (a set's `spread` and `row` names take it).
    pub field_types: std::collections::BTreeMap<String, serde_json::Value>,
    /// For a list result: the type of each item field, where the model
    /// says it (a set's `rows` columns take them).
    pub item_types:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
    /// For a list result: the most items it holds.
    pub item_max: std::collections::BTreeMap<String, usize>,
}

impl Ports {
    /// The path below `input` a template like `${input}` or
    /// `${input.rows}` reads; `None` for any other template.
    pub fn input_path(template: &serde_json::Value) -> Option<Vec<String>> {
        let text = template.as_str()?.trim();
        let inner = text.strip_prefix("${")?.strip_suffix('}')?.trim();
        let mut parts = inner.split('.').map(str::trim);
        (parts.next() == Some("input")).then_some(())?;
        let path: Vec<String> = parts.map(str::to_owned).collect();
        let name =
            |p: &String| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        path.iter().all(name).then_some(path)
    }

    /// Adds the input `field` below `prefix`, once.
    pub fn read(&mut self, prefix: &[String], field: &str) {
        let mut path = prefix.to_vec();
        path.push(field.to_owned());
        if !self.inputs.contains(&path) {
            self.inputs.push(path);
        }
    }
}

/// What the blocks of a bundle read and give, by block name (`None` for a
/// block that does not tell).
pub type BlockPorts<'a> = dyn Fn(&str) -> Result<Option<Ports>, String> + 'a;

/// A block formulas call by name without the processor (`BLOCK(…)`, a
/// set's `block` entry): what it reads and gives, and its value for the
/// input record a call builds.
#[cfg(feature = "legacy-rhai")]
pub trait Callable: Send + Sync {
    /// What it reads and gives; `None` when it does not tell.
    fn ports(&self) -> Option<Ports>;
    /// Its value for `input`.
    fn call(&self, input: rhai::Dynamic) -> Result<rhai::Dynamic, String>;
}
