//! Built-in node `metric`: a business count or gauge by `name` (exposed as
//! `decyra_business_*`), or a write to a family the bundle declares by
//! `family` (exposed under exactly its name): a counter adds, a gauge sets,
//! a histogram observes. With `each` (a list), it writes once per item, the
//! templates seeing `item` and `index`: many counts in one node, without a
//! block per item.

use decyra_model::Bundle;
use decyra_model::metrics::FamilyKind;
use decyra_sdk::{CompileCx, Eval, Template, parse_config};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::plan::Plan;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct MetricConfig {
    /// A business metric, `[a-z][a-z0-9_]*`, e.g. `decisions`; not with `family`.
    name: Option<String>,
    /// A family declared in a `Metrics` resource, e.g. `shop_score`; its
    /// kind and labels come from the declaration.
    family: Option<String>,
    /// Label → value (templates), e.g. `{zone: "${nodes.score.zone}"}`.
    /// With `family`: exactly the declared labels.
    #[serde(default)]
    labels: Map<String, Value>,
    /// A template: what a counter adds (1 by default), the value a gauge
    /// sets, what a histogram observes.
    value: Option<Value>,
    /// With `name`: `counter` (default: adds up) or `gauge` (the latest
    /// value, e.g. a drift figure or a queue length).
    kind: Option<MetricKind>,
    /// A template giving a list: one write per item (`item`, `index` in
    /// `labels` and `value`); an empty list or `null` writes nothing.
    each: Option<Value>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum MetricKind {
    #[default]
    Counter,
    Gauge,
}

pub(crate) struct MetricNode {
    each: Option<Template>,
    write: Write,
}

pub(crate) enum Write {
    Business {
        name: String,
        labels: Template,
        value: Option<Template>,
        /// Sets the value instead of adding it.
        gauge: bool,
    },
    Family(FamilyWrite),
}

/// A write to a declared family.
pub(crate) struct FamilyWrite {
    family: String,
    kind: FamilyKind,
    /// The declared label names, in order.
    order: Vec<String>,
    labels: Template,
    value: Option<Template>,
}

fn business_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub(crate) fn compile(
    config: &decyra_sdk::Config,
    module_cx: &mut CompileCx,
    bundle: &Bundle,
) -> Result<MetricNode, String> {
    let config: MetricConfig = parse_config(config)?;
    let value = (config.value.as_ref())
        .map(|v| module_cx.template(v))
        .transpose()?;
    let labels = module_cx.template(&Value::Object(config.labels.clone()))?;
    let each = (config.each.as_ref())
        .map(|v| module_cx.template(v))
        .transpose()?;
    let write = match (config.name, config.family) {
        (Some(name), None) => business(name, &config.labels, labels, value, config.kind),
        (None, Some(family)) if config.kind.is_none() => {
            declared(family, &config.labels, labels, value, bundle)
        }
        (None, Some(_)) => Err("kind comes from the family's declaration".into()),
        _ => Err("a metric needs either name or family".into()),
    }?;
    Ok(MetricNode { each, write })
}

fn business(
    name: String,
    given: &Map<String, Value>,
    labels: Template,
    value: Option<Template>,
    kind: Option<MetricKind>,
) -> Result<Write, String> {
    let reserved = |k: &str| k == "metric" || k == "pipeline";
    let bad_label = given.keys().any(|k| !business_name(k) || reserved(k));
    if !business_name(&name) || bad_label {
        return Err(
            "metric and label names must match [a-z][a-z0-9_]* (not metric, pipeline)".into(),
        );
    }
    let gauge = kind.unwrap_or_default() == MetricKind::Gauge;
    if gauge && value.is_none() {
        return Err("a gauge needs value".into());
    }
    Ok(Write::Business {
        name,
        labels,
        value,
        gauge,
    })
}

fn declared(
    family: String,
    given: &Map<String, Value>,
    labels: Template,
    value: Option<Template>,
    bundle: &Bundle,
) -> Result<Write, String> {
    let spec = bundle
        .metric_family(&family)
        .ok_or_else(|| format!("family '{family}' is not declared"))?;
    let mut names: Vec<&String> = given.keys().collect();
    let mut declared: Vec<&String> = spec.labels.iter().collect();
    names.sort();
    declared.sort();
    if names != declared {
        return Err(format!(
            "family '{family}' takes exactly the labels {:?}",
            spec.labels
        ));
    }
    if spec.kind != FamilyKind::Counter && value.is_none() {
        return Err(format!("family '{family}' needs value"));
    }
    Ok(Write::Family(FamilyWrite {
        family,
        kind: spec.kind,
        order: spec.labels.clone(),
        labels,
        value,
    }))
}

/// Hands the write to the host (once per item with `each`); the output
/// says what was written.
pub(crate) fn run(node: &MetricNode, plan: &Plan, ev: &mut Eval<'_>) -> Result<Value, String> {
    let Some(each) = &node.each else {
        return node.write.run(plan, ev, &[]);
    };
    let items = match ev.template(each)? {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other => return Err(format!("metric: each must be a list, not {other}")),
    };
    let mut written = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let index = Value::from(index);
        written.push(
            node.write
                .run(plan, ev, &[("item", item), ("index", &index)])?,
        );
    }
    Ok(Value::Array(written))
}

impl Write {
    fn run(
        &self,
        plan: &Plan,
        ev: &mut Eval<'_>,
        extra: &[(&str, &Value)],
    ) -> Result<Value, String> {
        match self {
            Self::Business {
                name,
                labels,
                value,
                gauge,
            } => {
                let amount = amount(ev, value.as_ref(), extra)?;
                if !gauge && amount < 0.0 {
                    return Err(format!("metric '{name}': a counter cannot decrease"));
                }
                let labels = label_values(ev, labels, extra)?;
                match &plan.observer {
                    Some(observer) if *gauge => observer.gauge(&plan.name, name, &labels, amount),
                    Some(observer) => observer.count(&plan.name, name, &labels, amount),
                    None => {}
                }
                Ok(serde_json::json!({"metric": name, "value": amount}))
            }
            Self::Family(write) => write.run(plan, ev, extra),
        }
    }
}

impl FamilyWrite {
    fn run(
        &self,
        plan: &Plan,
        ev: &mut Eval<'_>,
        extra: &[(&str, &Value)],
    ) -> Result<Value, String> {
        let family = &self.family;
        let amount = amount(ev, self.value.as_ref(), extra)?;
        if self.kind == FamilyKind::Counter && amount < 0.0 {
            return Err(format!("family '{family}': a counter cannot decrease"));
        }
        let given = label_values(ev, &self.labels, extra)?;
        let labels: Vec<(String, String)> = (self.order.iter())
            .map(|name| {
                let value = given.iter().find(|(k, _)| k == name).map(|(_, v)| v);
                (name.clone(), value.cloned().unwrap_or_default())
            })
            .collect();
        if self.kind == FamilyKind::Gauge {
            crate::replace::note(family, &labels);
        }
        if let Some(observer) = &plan.observer {
            observer.record(family, &labels, amount);
        }
        Ok(serde_json::json!({"family": family, "value": amount}))
    }
}

fn amount(
    ev: &mut Eval<'_>,
    value: Option<&Template>,
    extra: &[(&str, &Value)],
) -> Result<f64, String> {
    match value {
        Some(template) => ev
            .template_with(template, extra)?
            .as_f64()
            .ok_or_else(|| "metric value must be a number".to_owned()),
        None => Ok(1.0),
    }
}

/// Label values as text: strings as they are, `null` empty, others as JSON.
fn label_values(
    ev: &mut Eval<'_>,
    labels: &Template,
    extra: &[(&str, &Value)],
) -> Result<Vec<(String, String)>, String> {
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    Ok(match ev.template_with(labels, extra)? {
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), text(v))).collect(),
        _ => Vec::new(),
    })
}

/// `replaceGauges` of a pipeline or block node: declared gauge families only.
pub(crate) fn check_replace(families: &[String], bundle: &Bundle) -> Result<(), String> {
    match families.iter().find(|name| {
        bundle
            .metric_family(name)
            .is_none_or(|f| f.kind != FamilyKind::Gauge)
    }) {
        Some(name) => Err(format!(
            "replaceGauges: '{name}' is not a declared gauge family"
        )),
        None => Ok(()),
    }
}
