//! The block contract: one description for every building block — built-in
//! node types, `kind: Block` of a bundle, and plugins. It names typed
//! inputs, outputs and parameters, and the sources and tables a block needs,
//! so a pipeline can be checked and resolved to slots when it loads.
//!
//! ```
//! use decyra_model::contract::{Contract, Param, ValueType};
//! let rarity = Contract::new("rarity", "1.0.0")
//!     .input("key", ValueType::Text)
//!     .param("table", Param::new(ValueType::Text).refers_to_table())
//!     .param("alpha", Param::new(ValueType::Number).default(50.into()))
//!     .output("surprise", ValueType::Number);
//! assert!(rarity.params["alpha"].default.is_some());
//! ```

mod derive;
mod types;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use types::ValueType;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Contract {
    /// What a step names, e.g. `lookup`.
    pub name: String,
    /// `major.minor.patch`; a breaking change needs a new major.
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Values the block reads: a step binds each to a value reference.
    #[serde(default)]
    pub inputs: BTreeMap<String, Port>,
    /// What the block puts out; the step's value is a record of them.
    #[serde(default)]
    pub outputs: BTreeMap<String, Port>,
    /// Literal settings of a step.
    #[serde(default)]
    pub params: BTreeMap<String, Param>,
    /// Sources and tables the block always needs (beyond its parameters).
    #[serde(default)]
    pub needs: Needs,
    /// Takes parameters it does not list (untyped, checked by the block).
    #[serde(default)]
    pub other_params: bool,
    /// The outputs are not (all) declared: paths below the step's value are
    /// not checked and have type `any`.
    #[serde(default)]
    pub open_outputs: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Port {
    #[serde(rename = "type")]
    pub kind: ValueType,
    /// May be missing or `null`.
    #[serde(default)]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Param {
    #[serde(rename = "type")]
    pub kind: ValueType,
    /// Used when a step does not set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// May be left out without a default.
    #[serde(default)]
    pub optional: bool,
    /// May be an expression `"${…}"`, evaluated per event.
    #[serde(default)]
    pub dynamic: bool,
    /// The value names a datasource or a bundle file; checked at load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refers: Option<Refers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Refers {
    /// A datasource of the bundle.
    Source,
    /// A file of the bundle (a table, a model).
    Table,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    /// Datasource names.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Bundle file paths.
    #[serde(default)]
    pub tables: Vec<String>,
}

impl Contract {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            description: None,
            inputs: BTreeMap::new(),
            outputs: BTreeMap::new(),
            params: BTreeMap::new(),
            needs: Needs::default(),
            other_params: false,
            open_outputs: false,
        }
    }

    #[must_use]
    pub fn input(mut self, name: &str, kind: ValueType) -> Self {
        self.inputs.insert(name.to_owned(), Port::new(kind));
        self
    }

    #[must_use]
    pub fn output(mut self, name: &str, kind: ValueType) -> Self {
        self.outputs.insert(name.to_owned(), Port::new(kind));
        self
    }

    #[must_use]
    pub fn param(mut self, name: &str, param: Param) -> Self {
        self.params.insert(name.to_owned(), param);
        self
    }

    /// The type of the value at `path` below a step of this block (empty:
    /// the whole value), or why there is none.
    pub fn value_type(&self, path: &[&str]) -> Result<ValueType, String> {
        let Some((first, rest)) = path.split_first() else {
            return Ok(if self.open_outputs {
                ValueType::Any
            } else {
                ValueType::Record
            });
        };
        let Some(port) = self.outputs.get(*first) else {
            if self.open_outputs {
                return Ok(ValueType::Any);
            }
            let known: Vec<&str> = self.outputs.keys().map(String::as_str).collect();
            return Err(format!(
                "expected one of the outputs [{}], found '{first}'",
                known.join(", ")
            ));
        };
        match (port.kind, rest.is_empty()) {
            (kind, true) => Ok(kind),
            (ValueType::Record | ValueType::Any, false) => Ok(ValueType::Any),
            (kind, false) => Err(format!("'{first}' is a {kind}, it has no fields")),
        }
    }
}

impl Port {
    pub fn new(kind: ValueType) -> Self {
        Self {
            kind,
            optional: false,
            description: None,
        }
    }
}

impl Param {
    pub fn new(kind: ValueType) -> Self {
        Self {
            kind,
            default: None,
            optional: false,
            dynamic: false,
            refers: None,
            description: None,
        }
    }

    #[must_use]
    pub fn default(mut self, value: Value) -> Self {
        self.default = Some(value);
        self
    }

    #[must_use]
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    #[must_use]
    pub fn dynamic(mut self) -> Self {
        self.dynamic = true;
        self
    }

    #[must_use]
    pub fn refers_to_source(mut self) -> Self {
        self.refers = Some(Refers::Source);
        self
    }

    #[must_use]
    pub fn refers_to_table(mut self) -> Self {
        self.refers = Some(Refers::Table);
        self
    }

    /// A step must set it.
    pub fn required(&self) -> bool {
        self.default.is_none() && !self.optional
    }
}
