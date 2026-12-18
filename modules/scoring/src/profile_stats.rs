//! Block `profile_stats`: many profile aggregates in one native step — what
//! scripts otherwise loop over record by record.
//!
//! Input `profiles` is the output of `profile_read` or a record of named
//! profile values, `now` the event's time in milliseconds, divided once
//! into the epoch seconds profiles keep. Every spec names the profile value
//! by a dot path (a part that is a number indexes a list), the field in it
//! and the op with its arguments:
//!
//! | op | value |
//! |---|---|
//! | `known` | the profile is there |
//! | `windowSum {field, seconds}` | `window` of the profile module |
//! | `distinct {field}` | `distinct_count` |
//! | `rate {field, key, of}` | `rate` of `key` and the names `of` |
//! | `since {field}` | `since`: seconds |
//! | `age {field}` | `age`: days |
//! | `zscore {field, value}` | `zscore` of `value` against the field's stats |
//! | `lookup {field, key, keyLeft, index}` | the field's value at `key` |
//! | `count {field}` | the field's number |
//! | `number {field}` | `number`: Python's `float()` of the field |
//! | `share {field, value}` | `share`: `value`'s share in a top-k field |
//! | `countShare {field, value}` | `count_share`: `value`'s share in counts |
//!
//! The math is the profile module's, not a second implementation: a script
//! step and this block give bit-identical values. A missing profile or
//! field leaves the name out of the record — never 0
//! (`docs/concepts/scoring-blocks.md`).

mod args;
mod plan;
mod value;

use decyra_sdk::contract::{Contract, Param, ValueType};
use decyra_sdk::{CompileCx, Config, Eval, Node, NodeType, Template, async_trait, parse_config};
use rhai::Dynamic;
use serde::Deserialize;
use serde_json::Value;

use crate::common::{Common, Record, contract};
use crate::read;
use crate::tables::Fallible;

pub(crate) struct ProfileStatsType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ProfileStatsConfig {
    #[serde(flatten)]
    common: Common,
    /// The `profile_read` output, or a record of named profile values.
    profiles: Value,
    /// The event's time in milliseconds.
    now: Value,
    /// The aggregates: a list or a table reference.
    specs: Value,
    /// Before every name of the record.
    #[serde(default)]
    prefix: String,
    /// A missing value keeps its name, as `()`, instead of being left out
    /// (for consumers that list every name, as a script setting `()` would).
    #[serde(default)]
    keep_missing: bool,
}

struct ProfileStatsNode {
    profiles: Template,
    now: Template,
    specs: Vec<plan::Compiled>,
    record: Record,
    keep_missing: bool,
}

impl NodeType for ProfileStatsType {
    fn kind(&self) -> &'static str {
        "profile_stats"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<ProfileStatsConfig>()
    }

    fn contract(&self) -> Contract {
        contract(
            "profile_stats",
            "Many profile aggregates in one step (known, window sums, distinct counts, rates, seconds since, ages, z-scores, pair lookups, counts)",
        )
        .input("profiles", ValueType::Any)
        .input("now", ValueType::Number)
        .param("specs", Param::new(ValueType::Any))
        .param("prefix", Param::new(ValueType::Text).default("".into()))
        .param("keepMissing", Param::new(ValueType::Bool).default(false.into()))
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let c: ProfileStatsConfig = parse_config(config)?;
        if c.common.variants.len() > 1 {
            return Err("profile_stats: takes no variants".into());
        }
        let tables = c.common.tables(cx)?;
        let specs = tables
            .each("profile-stats", &c.specs, plan::specs)?
            .swap_remove(0);
        drop(tables);
        let specs = plan::compiled(&specs, cx)?;
        let names: Vec<String> = (specs.iter())
            .map(|spec| format!("{}{}", c.prefix, spec.name))
            .collect();
        Ok(Box::new(ProfileStatsNode {
            profiles: cx.template(&c.profiles)?,
            now: cx.template(&c.now)?,
            record: Record::new(names.iter().map(String::as_str)),
            specs,
            keep_missing: c.keep_missing,
        }))
    }
}

#[async_trait]
impl Node for ProfileStatsNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev).map_err(|e| format!("profile_stats: {e}")))
    }
}

impl ProfileStatsNode {
    fn value(&self, ev: &mut Eval<'_>) -> Fallible<Dynamic> {
        let profiles = ev.value(&self.profiles)?;
        let now = seconds(&ev.value(&self.now)?)?;
        let mut values = Vec::with_capacity(self.specs.len());
        for spec in &self.specs {
            let value = spec.value(&profiles, now, ev)?;
            values.push(if self.keep_missing {
                Some(value.unwrap_or(Dynamic::UNIT))
            } else {
                value
            });
        }
        Ok(self.record.of_some(values.into_iter()))
    }
}

/// `now` in milliseconds as whole epoch seconds, the unit of profile times.
fn seconds(now: &Dynamic) -> Fallible<f64> {
    let millis = read::float_of(now).map_err(|e| format!("now: {e}"))?;
    if !millis.is_finite() {
        return Err("now: expected a timestamp in milliseconds".into());
    }
    Ok((millis / 1000.0).floor())
}
