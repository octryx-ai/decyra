//! Block `fusion`: many scores to few. Values are reduced per group
//! (`max`, `mean` ignoring NaN as numpy's `nanmax`/`nanmean`, or `sum` in
//! order), optionally each group's result taken against its tail table and
//! standardised (`(g - m) / s`), then summarised. The value is
//! `{values, count, mean, top, max, sum, peak, total[, named]}`:
//! - `count`: groups with a number; `mean`, `top` (mean of the `top`
//!   largest), `max` over the groups with NaN as 0, NaN when none counts;
//! - `sum`: numpy's sum with NaN as 0 and ±inf as the largest floats;
//! - `peak`: the largest, NaN ignored (−inf when all are NaN);
//! - `total`: the input values added in order;
//! - `named`: the group values under `keys` (with `prefix`).

use std::sync::Arc;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, Table, Template, async_trait, parse_config,
};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Pick, Record, contract, table_param};
use crate::json;
use crate::kern::{nan_to_num, sum};
use crate::read;
use crate::stats::{Reduce, Tail};
use crate::tables::{Fallible, Tables};

pub(crate) struct FusionType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FusionConfig {
    #[serde(flatten)]
    common: Common,
    /// The scores (a list of numbers).
    values: Value,
    /// Index lists into the values, one per group.
    groups: Value,
    /// How a group's values become one: `max`, `mean` (NaN ignored) or `sum` (in order).
    reduce: Reduce,
    /// A tail table per group (`[grid, p]`).
    #[serde(default)]
    tails: Option<Value>,
    /// `[m, s]` per group (`null`: NaN), applied last.
    #[serde(default)]
    scale: Option<Value>,
    /// For `top`: the mean of this many largest group values.
    #[serde(default)]
    top: Option<usize>,
    /// Names of the groups for `named`.
    #[serde(default)]
    keys: Option<Value>,
    /// Put before each name of the `named` result.
    #[serde(default)]
    prefix: String,
}

/// `(m, s)` per group, `None` for NaN.
type Scale = Vec<Option<(f64, f64)>>;

struct Model {
    groups: Arc<Vec<Vec<usize>>>,
    tails: Option<Arc<Vec<Tail>>>,
    scale: Option<Arc<Scale>>,
    named: Option<Record>,
}

struct FusionNode {
    pick: Pick,
    values: Template,
    models: Vec<Model>,
    reduce: Reduce,
    top: usize,
    record: Record,
}

const OUTPUTS: [&str; 8] = [
    "values", "count", "mean", "top", "max", "sum", "peak", "total",
];

impl NodeType for FusionType {
    fn kind(&self) -> &'static str {
        "fusion"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<FusionConfig>()
    }

    fn contract(&self) -> Contract {
        let mut c = contract(
            "fusion",
            "Group reductions of scores (max, mean, sum), their tails and summaries",
        )
        .input("values", ValueType::Vector)
        .param("reduce", Param::new(ValueType::Text))
        .param("top", Param::new(ValueType::Number).default(2.into()))
        .param("prefix", Param::new(ValueType::Text).default("".into()));
        for name in ["groups", "tails", "scale", "keys"] {
            c = c.param(name, table_param(ValueType::Any));
        }
        c = c
            .output("values", ValueType::Vector)
            .output("named", ValueType::Record);
        for name in &OUTPUTS[1..] {
            c = c.output(name, ValueType::Number);
        }
        c.open_outputs = false;
        c
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: FusionConfig = parse_config(config)?;
        let tables = c.common.tables(cx)?;
        let models = (0..tables.variants.len())
            .map(|i| model(&c, &tables, i))
            .collect::<Fallible<_>>()?;
        drop(tables);
        let fields = OUTPUTS
            .iter()
            .copied()
            .chain(c.keys.is_some().then_some("named"));
        Ok(Box::new(FusionNode {
            pick: c.common.pick(cx)?,
            values: cx.template(&c.values)?,
            models,
            reduce: c.reduce,
            top: c.top.unwrap_or(2),
            record: Record::new(fields),
        }))
    }
}

/// The groups, tails, scale and names of variant `i`.
fn model(c: &FusionConfig, tables: &Tables<'_, '_>, i: usize) -> Fallible<Model> {
    let groups = tables.of(i, "groups", Some(&c.groups), groups)?;
    let tails = tables.of(i, "tails", c.tails.as_ref(), Tail::list)?;
    let scale = tables.of(i, "scale", c.scale.as_ref(), pairs)?;
    let keys = tables.of(i, "keys", c.keys.as_ref(), json::texts)?;
    let groups = padded(groups.ok_or("fusion needs `groups`")?, keys.as_deref());
    let differs = |n: usize| n != groups.len();
    if keys.as_ref().is_some_and(|k| differs(k.len()))
        || scale.as_ref().is_some_and(|s| differs(s.len()))
    {
        return Err("fusion: keys or scale differ in number from the groups".into());
    }
    let named = keys.map(|k| {
        let names: Vec<String> = k.iter().map(|k| format!("{}{k}", c.prefix)).collect();
        Record::new(names.iter().map(String::as_str))
    });
    Ok(Model {
        groups,
        tails,
        scale,
        named,
    })
}

/// Groups up to the number of keys (a named group may have no values).
fn padded(groups: Arc<Vec<Vec<usize>>>, keys: Option<&Vec<String>>) -> Arc<Vec<Vec<usize>>> {
    match keys {
        Some(k) if k.len() > groups.len() => {
            let mut more = (*groups).clone();
            more.resize(k.len(), Vec::new());
            Arc::new(more)
        }
        _ => groups,
    }
}

/// Index lists, or a group label per value (groups `0..=max`).
fn groups(v: &Value) -> Fallible<Vec<Vec<usize>>> {
    let items = json::list(v)?;
    if items.is_empty() || !items.iter().all(Value::is_u64) {
        return json::groups(v, usize::MAX);
    }
    let labels = json::indices(v)?;
    let mut out = vec![Vec::new(); labels.iter().max().map_or(0, |m| m + 1)];
    for (i, &label) in labels.iter().enumerate() {
        out[label].push(i);
    }
    Ok(out)
}

/// `[[m, s] | null, …]`.
fn pairs(v: &Value) -> Fallible<Scale> {
    (json::list(v)?.iter())
        .map(|p| match p.as_array().map(Vec::as_slice) {
            None if p.is_null() => Ok(None),
            Some([m, s, ..]) => Ok(Some((json::number(m), json::number(s)))),
            _ => Err("expected [m, s] or null".to_owned()),
        })
        .collect()
}

#[async_trait]
impl Node for FusionNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("fusion: {e}")))
    }
}

impl FusionNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let model = &self.models[self.pick.index(ev)?];
        let x = read::floats(&ev.value(&self.values)?)?;
        if model.groups.iter().flatten().any(|&i| i >= x.len()) {
            return Err(format!(
                "a group names an index beyond the {} values",
                x.len()
            ));
        }
        let mut g: Vec<f64> = model
            .groups
            .iter()
            .map(|group| self.reduce.apply(&x, group))
            .collect();
        if let Some(tails) = &model.tails {
            g = g
                .iter()
                .enumerate()
                .map(|(i, &v)| tails.get(i).map_or(f64::NAN, |t| t.surprise(v)))
                .collect();
        }
        if let Some(scale) = &model.scale {
            g = g
                .iter()
                .zip(scale.iter())
                .map(|(&v, ms)| ms.map_or(f64::NAN, |(m, s)| (v - m) / s))
                .collect();
        }
        let total = x.iter().fold(0.0, |s, &v| s + v);
        let named = model.named.as_ref().map(|r| r.floats(&g));
        let numbers = summaries(&g, self.top, total);
        let fields = std::iter::once(Table::of_floats(g))
            .chain(numbers.into_iter().map(Dynamic::from_float))
            .chain(named);
        Ok(self.record.of(fields))
    }
}

/// count, mean, top, max, sum, peak, total.
#[allow(clippy::cast_precision_loss)]
fn summaries(g: &[f64], top: usize, total: f64) -> [f64; 7] {
    let count = g.iter().filter(|v| !v.is_nan()).count();
    let zeroed: Vec<f64> = g.iter().map(|&v| nan_to_num(v)).collect();
    let mut sorted = zeroed.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let k = top.min(sorted.len());
    let some = |v: f64| if count > 0 { v } else { f64::NAN };
    let peak = g.iter().fold(
        f64::NEG_INFINITY,
        |m, &v| if !v.is_nan() && v > m { v } else { m },
    );
    [
        count as f64,
        some(sum(&zeroed) / count.max(1) as f64),
        some(sum(&sorted[..k]) / count.clamp(1, top.max(1)) as f64),
        some(sorted.first().copied().unwrap_or(f64::NAN)),
        sum(&zeroed),
        if g.is_empty() { f64::NAN } else { peak },
        total,
    ]
}
