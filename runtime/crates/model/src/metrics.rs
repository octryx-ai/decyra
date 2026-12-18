//! Metrics: metric families a bundle declares (`kind: Metrics`). `metric`
//! nodes write to them (`family:`) and the processor exposes each under
//! exactly its name, e.g. `shop_score` or `shop_rule_hits_total`.
//!
//! Sample names: a gauge writes `<name>`; a counter `<base>_total`, where
//! `<base>` is the name without a trailing `_total` (`hits` and `hits_total`
//! both write `hits_total`); a histogram `<name>_bucket`, `<name>_sum` and
//! `<name>_count`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

/// The prefix of the platform's own series; refused for declared families.
pub const RESERVED_PREFIX: &str = "decyra_";

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MetricsSpec {
    /// Families by name.
    pub families: BTreeMap<String, Family>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Family {
    pub kind: FamilyKind,
    /// The `# HELP` text.
    pub help: String,
    /// Label names, in the order they are written; every write sets all.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Histograms: the upper bounds of the buckets, ascending (`+Inf` is
    /// always added).
    #[serde(default)]
    pub buckets: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FamilyKind {
    /// Adds up (`value` added, 1 by default).
    Counter,
    /// The latest value (`value` set).
    Gauge,
    /// Observations in buckets (`value` observed).
    Histogram,
}

impl Family {
    /// The family's name as exposed in `# HELP` and `# TYPE`: a counter's
    /// without `_total`.
    pub fn base<'a>(&self, name: &'a str) -> &'a str {
        match self.kind {
            FamilyKind::Counter => name.strip_suffix("_total").unwrap_or(name),
            _ => name,
        }
    }

    /// Every name the family takes in the output (its base and its samples).
    pub fn names(&self, name: &str) -> Vec<String> {
        let base = self.base(name);
        let suffixes: &[&str] = match self.kind {
            FamilyKind::Counter => &["", "_total"],
            FamilyKind::Gauge => &[""],
            FamilyKind::Histogram => &["", "_bucket", "_sum", "_count"],
        };
        suffixes.iter().map(|s| format!("{base}{s}")).collect()
    }

    /// The problems of the family declared as `name`.
    pub(crate) fn problems(&self, name: &str) -> Vec<String> {
        let mut problems = Vec::new();
        if !is_name(name) || name.starts_with("__") || name.starts_with(RESERVED_PREFIX) {
            problems.push(format!(
                "family '{name}': the name must match [a-zA-Z_][a-zA-Z0-9_]* and not start with '__' or '{RESERVED_PREFIX}'"
            ));
        }
        let mut seen = BTreeSet::new();
        for label in &self.labels {
            let reserved =
                label.starts_with("__") || (self.kind == FamilyKind::Histogram && label == "le");
            if !is_name(label) || reserved || !seen.insert(label) {
                problems.push(format!(
                    "family '{name}': label '{label}' is invalid, reserved or given twice"
                ));
            }
        }
        problems.extend(self.bucket_problem(name));
        problems
    }

    fn bucket_problem(&self, name: &str) -> Option<String> {
        let histogram = self.kind == FamilyKind::Histogram;
        let ascending = self.buckets.windows(2).all(|w| w[0] < w[1]);
        let finite = self.buckets.iter().all(|b| b.is_finite());
        match (histogram, self.buckets.is_empty()) {
            (false, false) => Some(format!("family '{name}': only a histogram has buckets")),
            (true, true) => Some(format!("family '{name}': a histogram needs buckets")),
            (true, false) if !ascending || !finite => Some(format!(
                "family '{name}': buckets must be finite and strictly ascending"
            )),
            _ => None,
        }
    }
}

/// Prometheus metric and label names, without colons (those are for
/// recording rules).
fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
