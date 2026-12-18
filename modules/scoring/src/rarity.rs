//! Block `rarity`: how unusual observations are in their context, `-ln p`
//! of a back-off probability over count tables (`stats::backoff`), for many
//! experts at once. Each expert reads one observation (a text of the
//! record `observations`; missing or `()` gives NaN) and a chain of
//! context parts: one list `context` for all experts, or per expert the
//! named parts of the record `context` its table lists. A table without
//! data (no `nk`) gives NaN. The value is a record `<prefix><expert>`.
//!
//! `tables` is either a map from expert to table (with `experts` naming
//! them in order and one shared context list), or a list of
//! `[expert, table, [context part names]]` (the first `count`).

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::{Dynamic, ImmutableString};
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, Record, contract, table_param};
use crate::counts::{Backoff, Smoothing};
use crate::json;
use crate::read::{self, Names};
use crate::tables::Fallible;

pub(crate) struct RarityType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RarityConfig {
    #[serde(flatten)]
    common: Common,
    /// A record of observation texts by expert.
    observations: Value,
    /// The context parts: a list (shared), or a record of named parts.
    context: Value,
    /// Per expert its count table: a map from expert to table (with `experts`), or a list of
    /// `[expert, table, [context part names]]`.
    tables: Value,
    /// With a map of tables: the experts, in order.
    #[serde(default)]
    experts: Option<Value>,
    /// With a list of tables: how many of them are used (the first `count`).
    #[serde(default)]
    count: Option<Value>,
    /// The back-off weight α in `p_l = (n + α p_{l-1}) / (N + α)` (a number, or one per expert).
    alpha: Value,
    /// Joins the context values of a level into its key in the count table.
    sep: Value,
    /// Joins a context key and the observation in the count table.
    bsep: Value,
    /// Put before each expert's name in the result (`<prefix><expert>`).
    #[serde(default)]
    prefix: String,
}

/// One expert: its table and, per expert, the names of its context parts.
struct Expert {
    table: Option<Backoff>,
    chain: Option<Vec<String>>,
}

type Experts = Vec<(String, Expert)>;

struct Model {
    experts: Arc<Experts>,
    observations: Names,
    /// The distinct context part names and each expert's parts among them.
    parts: Option<(Names, Vec<Vec<usize>>)>,
    smoothing: Smoothing,
    record: Record,
}

struct RarityNode {
    pick: Pick,
    observations: Template,
    context: Template,
    models: Vec<Arc<Model>>,
}

impl NodeType for RarityType {
    fn kind(&self) -> &'static str {
        "rarity"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<RarityConfig>()
    }

    fn contract(&self) -> Contract {
        let mut c = contract("rarity", "How unusual observations are in their context: -ln of a back-off probability over count tables")
            .input("observations", ValueType::Record)
            .input("context", ValueType::Any)
            .param("prefix", Param::new(ValueType::Text).default("".into()));
        for name in ["tables", "experts", "count", "alpha", "sep", "bsep"] {
            c = c.param(name, table_param(ValueType::Any));
        }
        c
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: RarityConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let models = (0..tables.variants.len())
            .map(|i| model(&c, &tables, i))
            .collect::<Fallible<_>>()?;
        drop(tables);
        Ok(Box::new(RarityNode {
            pick: c.common.pick(cx)?,
            observations: cx.template(&c.observations)?,
            context: cx.template(&c.context)?,
            models,
        }))
    }
}

fn model(
    c: &RarityConfig,
    tables: &crate::tables::Tables<'_, '_>,
    i: usize,
) -> Fallible<Arc<Model>> {
    let text = |name: &str, v: &Value| -> Fallible<String> {
        Ok((*tables.each(name, v, json::text)?[i]).clone())
    };
    let count = match &c.count {
        Some(v) => Some(*tables.each("count", v, json::index)?[i]),
        None => None,
    };
    let experts = match &c.experts {
        Some(names) => {
            let names = Arc::clone(&tables.each("experts", names, json::texts)?[i]);
            Arc::clone(
                &tables.each(&format!("tables:{}", names.join(",")), &c.tables, |t| {
                    by_name(t, &names)
                })?[i],
            )
        }
        None => Arc::clone(&tables.each("tables", &c.tables, |t| listed(t, count))?[i]),
    };
    let names: Vec<Option<String>> = experts.iter().map(|(n, _)| Some(n.clone())).collect();
    let smoothing = Smoothing {
        alpha: *tables.each("alpha", &c.alpha, |v| Ok(json::number(v)))?[i],
        sep: text("sep", &c.sep)?,
        bsep: text("bsep", &c.bsep)?,
    };
    let keys: Vec<String> = experts
        .iter()
        .map(|(n, _)| format!("{}{n}", c.prefix))
        .collect();
    Ok(Arc::new(Model {
        parts: parts(&experts),
        observations: Names::new(&names),
        record: Record::new(keys.iter().map(String::as_str)),
        experts,
        smoothing,
    }))
}

/// The distinct part names of per-expert chains, and each chain's indices.
fn parts(experts: &Experts) -> Option<(Names, Vec<Vec<usize>>)> {
    if experts.iter().all(|(_, e)| e.chain.is_none()) {
        return None;
    }
    let mut distinct: Vec<String> = Vec::new();
    let chains = (experts.iter())
        .map(|(_, e)| {
            (e.chain.iter().flatten())
                .map(|p| {
                    distinct.iter().position(|d| d == p).unwrap_or_else(|| {
                        distinct.push(p.clone());
                        distinct.len() - 1
                    })
                })
                .collect()
        })
        .collect();
    let names: Vec<Option<String>> = distinct.into_iter().map(Some).collect();
    Some((Names::new(&names), chains))
}

/// Experts of a map `{expert: table}` in the order of `names`.
fn by_name(t: &Value, names: &[String]) -> Fallible<Experts> {
    (names.iter())
        .map(|n| {
            let table = t.get(n).map(Backoff::parse).transpose()?.flatten();
            Ok((n.clone(), Expert { table, chain: None }))
        })
        .collect()
}

/// Experts of a list `[[expert, table, [parts]], …]`, the first `count`.
fn listed(t: &Value, count: Option<usize>) -> Fallible<Experts> {
    let items = json::list(t)?;
    let items = &items[..count.unwrap_or(items.len()).min(items.len())];
    (items.iter())
        .map(|item| match json::list(item)? {
            [name, table, chain, ..] => {
                let expert = Expert {
                    table: Backoff::parse(table)?,
                    chain: Some(json::texts(chain)?),
                };
                Ok((json::text(name)?, expert))
            }
            _ => Err("an expert is [name, table, [context parts]]".to_owned()),
        })
        .collect()
}

#[async_trait]
impl Node for RarityNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("rarity: {e}")))
    }
}

impl RarityNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let model = &self.models[self.pick.index(ev)?];
        let observations = model
            .observations
            .values(&read::records(&ev.value(&self.observations)?))?;
        let context = ev.value(&self.context)?;
        let shared = if model.parts.is_none() {
            texts(&context)?
        } else {
            Vec::new()
        };
        let named: Vec<ImmutableString> = match &model.parts {
            Some((names, _)) => (names.values(&read::records(&context))?.into_iter())
                .map(|v| v.map_or_else(|| "()".into(), |v| v.to_string().into()))
                .collect(),
            None => Vec::new(),
        };
        let mut out = Vec::with_capacity(model.experts.len());
        for (k, (name, expert)) in model.experts.iter().enumerate() {
            let observation = match &observations[k] {
                Some(v) if v.is_unit() => None,
                Some(v) => Some(
                    v.read_lock::<ImmutableString>()
                        .map(|s| s.clone())
                        .ok_or_else(|| format!("observation '{name}': expected a text"))?,
                ),
                None => None,
            };
            let (Some(table), Some(o)) = (&expert.table, observation) else {
                out.push(f64::NAN);
                continue;
            };
            let chain: Vec<&str> = match &model.parts {
                Some((_, chains)) => chains[k].iter().map(|&p| named[p].as_str()).collect(),
                None => shared.iter().map(ImmutableString::as_str).collect(),
            };
            out.push(-table.probability(&o, &chain, &model.smoothing).ln());
        }
        Ok(model.record.floats(&out))
    }
}

/// The texts of a list (each value as a script shows it).
fn texts(value: &Dynamic) -> Fallible<Vec<ImmutableString>> {
    let items = (value.read_lock::<rhai::Array>().map(|a| a.clone()))
        .or_else(|| value.read_lock::<decyra_sdk::Table>().map(|t| t.values()))
        .ok_or("context: expected a list of texts")?;
    Ok(items.iter().map(|v| v.to_string().into()).collect())
}
