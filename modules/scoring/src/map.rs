//! Block `map`: the stream map pattern as data. A step starts from one map
//! (`from`), lays further maps over it (`merge`, later wins) and then
//! copies, renames, sets, defaults and drops fields — what stream scripts
//! otherwise do with `+=`, `remove` and assignments, without a script run.
//!
//! The order is fixed: from → merge → keep → copy → rename → set →
//! default → drop. `keep` projects the merged map to the fields it lists
//! (absent ones stay absent), so the operations after it only add to that
//! projection. Copies read the merged map before renames move fields, so a copy
//! keeps a field's old name alive; `set` overrides whatever came before,
//! `default` fills only what is still absent or `()`, and `drop` comes
//! last so it also removes fields that merging or copying brought in.
//! Within `copy` and `rename` every source is read before any target is
//! written: the entries do not see each other, their order does not matter.
//!
//! `set` and `default` values are literals or `${…}` templates over the
//! earlier steps (the template syntax of every step); literals are built
//! once at load time, a default's template runs only when it is needed.

mod plan;
mod rename_all;

use std::collections::BTreeMap;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::{Map, Value};

pub(crate) struct MapType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MapConfig {
    /// The map to start from: a value reference (a step, or a path into one).
    from: Value,
    /// Maps laid over it in order, later wins: a reference or a list of them.
    #[serde(default)]
    merge: Option<Value>,
    /// In `merge`, a `null` value removes the field instead of writing `null`.
    #[serde(default, rename = "nullRemoves")]
    null_removes: bool,
    /// In `merge`, a `null` value leaves the field as it is.
    #[serde(default, rename = "nullSkips")]
    null_skips: bool,
    /// The only fields of the merged map that stay (before the other
    /// operations); without it every field stays.
    #[serde(default)]
    keep: Option<Vec<String>>,
    /// Field → value (a literal or a `${…}` template); overrides.
    #[serde(default)]
    set: Map<String, Value>,
    /// Old field name → new field name.
    #[serde(default)]
    rename: BTreeMap<String, String>,
    /// Every field whose name matches a pattern renamed (after `rename`).
    #[serde(default, rename = "renameAll")]
    rename_all: Option<rename_all::RenameAllConfig>,
    /// Source field → target field; the source stays.
    #[serde(default)]
    copy: BTreeMap<String, String>,
    /// Fields removed at the end.
    #[serde(default)]
    drop: Vec<String>,
    /// Every field holding the empty text removed, after `drop`.
    #[serde(default, rename = "dropEmpty")]
    drop_empty: bool,
    /// Field → value, only when the field is absent or `()`.
    #[serde(default)]
    default: Map<String, Value>,
}

struct MapNode {
    from: Template,
    merge: Option<Template>,
    nulls: plan::Nulls,
    ops: plan::Ops,
}

impl NodeType for MapType {
    fn kind(&self) -> &'static str {
        "map"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<MapConfig>()
    }

    fn contract(&self) -> Contract {
        let record = || Param::new(ValueType::Record).optional();
        let mut c = Contract::new("map", "1.0.0")
            .input("from", ValueType::Any)
            .input("merge", ValueType::Any)
            .param("set", record())
            .param("keep", Param::new(ValueType::List).optional())
            .param("rename", record())
            .param("copy", record())
            .param("drop", Param::new(ValueType::List).optional())
            .param("dropEmpty", Param::new(ValueType::Bool).optional())
            .param("nullRemoves", Param::new(ValueType::Bool).optional())
            .param("nullSkips", Param::new(ValueType::Bool).optional())
            .param("renameAll", record())
            .param("default", record());
        c.description = Some(
            "A map from another, with maps merged over it, projected to fields, and fields copied, renamed, set, defaulted and dropped"
                .to_owned(),
        );
        if let Some(port) = c.inputs.get_mut("merge") {
            port.optional = true;
        }
        c.open_outputs = true;
        c
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: MapConfig = parse_config(config)?;
        let ops = plan::Ops::compile(
            &plan::Written {
                keep: c.keep.as_deref(),
                set: &c.set,
                rename: &c.rename,
                rename_all: c.rename_all.as_ref(),
                copy: &c.copy,
                drop: &c.drop,
                drop_empty: c.drop_empty,
                default: &c.default,
            },
            cx,
        )
        .map_err(|e| format!("map: {e}"))?;
        Ok(Box::new(MapNode {
            from: cx.template(&c.from)?,
            merge: c.merge.as_ref().map(|m| cx.template(m)).transpose()?,
            nulls: match (c.null_removes, c.null_skips) {
                (true, true) => return Err("map: `nullRemoves` or `nullSkips`, not both".into()),
                (true, false) => plan::Nulls::Remove,
                (false, true) => plan::Nulls::Skip,
                (false, false) => plan::Nulls::Write,
            },
            ops,
        }))
    }
}

#[async_trait]
impl Node for MapNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev))
    }
}

impl MapNode {
    fn value(&self, ev: &mut Eval<'_>) -> Result<Dynamic, String> {
        let from = ev.value(&self.from)?;
        let mut map = plan::into_map(from)
            .map_err(|found| format!("map: `from` is not a map, found {found}"))?;
        if let Some(merge) = &self.merge {
            plan::merge(&mut map, ev.value(merge)?, self.nulls).map_err(|e| format!("map: {e}"))?;
        }
        self.ops
            .apply(&mut map, ev)
            .map_err(|e| format!("map: {e}"))?;
        Ok(Dynamic::from_map(map))
    }
}
