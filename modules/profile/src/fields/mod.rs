//! Field types of a profile. Every type has `empty`, `merge` (the same
//! result in any order) and `read` (the derived view). An event never edits
//! a profile; its contribution is merged into the stored value.

mod ages;
mod buckets;
mod by_key;
mod collections;
mod history;
mod ids;
mod keyed;
mod links;
mod outcomes;
mod scalar;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Field {
    /// A number that only grows.
    Counter {},
    /// A count per category: `{category: n}`.
    Counts {},
    /// Counts per time bucket (`{bucket_start: n}`), newest `keep` buckets.
    #[serde(rename_all = "camelCase")]
    Window { bucket_seconds: i64, keep: i64 },
    /// The earliest value seen.
    Earliest {},
    /// The latest value seen.
    Latest {},
    /// The most recent value with its time: `[t, value]`.
    Last {},
    /// `Last` per key: `{key: [t, value]}`.
    LastByKey {},
    /// The first value per key: `{key: [t, value]}`, the earlier time wins.
    EarliestByKey {},
    /// Add and remove per key, the later time wins: `{key: [t, present, payload]}`,
    /// the `n` keys changed most recently (removals included).
    KeyedSet { n: usize },
    /// Per time bucket and key a count and named sums, overall and per outcome:
    /// `{bucket_start: {key: [n, sums…, per outcome n, sums…]}}`, newest `keep` buckets.
    /// With `maxRows` at most that many bucket × key rows, newest first;
    /// `rowOrder: created` orders the rows of a bucket by their creation.
    #[serde(rename_all = "camelCase")]
    BucketsByKey {
        bucket_seconds: i64,
        keep: i64,
        #[serde(default)]
        sums: Vec<String>,
        #[serde(default)]
        outcomes: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_rows: Option<usize>,
        #[serde(default, skip_serializing_if = "RowOrder::is_key")]
        row_order: RowOrder,
    },
    /// `[count, sum, sum of squares, max]` over scaled integers.
    Stats {
        #[serde(default = "scale")]
        scale: i64,
    },
    /// `Stats` for the `k` largest keys, the rest merged into `others`.
    StatsByKey { k: usize },
    /// The `k` most frequent values `{items: {v: [n, last_t]}, others: n}`.
    TopK { k: usize },
    /// Distinct values: exact up to `limit`, then a `HyperLogLog` sketch.
    Distinct {
        #[serde(default = "limit")]
        limit: usize,
    },
    /// Per partner `[requests, first, last, passes, first_pass, last_pass(, stats)]`,
    /// the `n` most recently seen; with `stats` a 7th column, the running
    /// statistics of the value (count, sum, …) as a `stats` field keeps them.
    Links {
        n: usize,
        #[serde(default)]
        stats: bool,
        /// The former name of `stats`: refused by `check`, which names the
        /// replacement (a stored schema is renamed before comparing).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<bool>,
    },
    /// Per key `[first, last, count]` overall, then the same per outcome of
    /// `outcomes` (order kept), then the last-seen `attributes` as one list
    /// of `[t, value]`; the `n` keys seen most recently, with `maxAgeSeconds`
    /// only those seen that long before the newest.
    #[serde(rename_all = "camelCase")]
    OutcomesByKey {
        outcomes: Vec<String>,
        n: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attributes: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_age_seconds: Option<i64>,
    },
    /// The `n` most recent `[t, id, payload]`, newest first. With `byId` a
    /// later event for a kept id fills the fields of that record instead.
    #[serde(rename_all = "camelCase")]
    Recent {
        n: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_id: bool,
    },
    /// Entries waiting for a later event; a closed id wins over an open one.
    #[serde(rename_all = "camelCase")]
    OpenEntries {
        n: usize,
        keep_seconds: i64,
        #[serde(default = "closed_keep")]
        closed_keep_seconds: i64,
        #[serde(default = "closed_n")]
        closed_n: usize,
    },
    /// The event ids `profile_update` applied, `{id: t}`: the `n` newest,
    /// with `keepSeconds` only those within that span of the newest.
    #[serde(rename_all = "camelCase")]
    EventIds {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        n: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keep_seconds: Option<i64>,
    },
    /// Written as a whole by a job, never merged.
    Computed {},
}

/// The order of the rows inside a bucket of `bucketsByKey`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum RowOrder {
    /// The larger key first; nothing more is stored.
    #[default]
    Key,
    /// The row created last first: each row keeps the contribution time of
    /// its first contribution.
    Created,
}

impl RowOrder {
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn is_key(&self) -> bool {
        *self == Self::Key
    }
}

fn scale() -> i64 {
    1000
}
fn limit() -> usize {
    32
}
fn closed_keep() -> i64 {
    3600
}
fn closed_n() -> usize {
    50
}

impl Field {
    /// What the type alone cannot say: e.g. outcomes named twice.
    pub fn check(&self) -> Result<(), String> {
        if let Self::Links {
            amount: Some(_), ..
        } = self
        {
            return Err(
                "links: `amount` is now `stats` (the 7th column per partner: \
                        running statistics of the value)"
                    .into(),
            );
        }
        by_key::check(self)
    }

    pub fn is_computed(&self) -> bool {
        matches!(self, Self::Computed { .. })
    }

    /// The type of its value in `profile_read`, stored or as a view.
    pub fn value_type(&self, view: bool) -> &'static str {
        match (self, view) {
            (Self::Counter { .. }, _) | (Self::Distinct { .. }, true) => "number",
            (Self::Last { .. }, true)
            | (Self::Earliest { .. } | Self::Latest { .. } | Self::Computed { .. }, _) => "any",
            (Self::Last { .. } | Self::Stats { .. }, false) | (Self::Recent { .. }, _) => "list",
            _ => "map",
        }
    }

    pub fn empty(&self) -> Value {
        match self {
            Self::Counter { .. } => Value::from(0),
            Self::Counts { .. }
            | Self::Window { .. }
            | Self::LastByKey { .. }
            | Self::EarliestByKey { .. }
            | Self::KeyedSet { .. }
            | Self::BucketsByKey { .. }
            | Self::Links { .. }
            | Self::EventIds { .. }
            | Self::OutcomesByKey { .. } => Value::Object(serde_json::Map::new()),
            Self::Earliest { .. }
            | Self::Latest { .. }
            | Self::Last { .. }
            | Self::Computed { .. } => Value::Null,
            Self::Stats { .. } => scalar::stats_empty(),
            Self::StatsByKey { .. } => {
                serde_json::json!({"items": {}, "others": scalar::stats_empty()})
            }
            Self::TopK { .. } => serde_json::json!({"items": {}, "others": 0}),
            Self::Distinct { .. } => serde_json::json!({"members": [], "sketch": null}),
            Self::Recent { .. } => Value::Array(Vec::new()),
            Self::OpenEntries { .. } => serde_json::json!({"open": {}, "closed": {}}),
        }
    }

    pub fn merge(&self, a: &Value, b: &Value) -> Result<Value, String> {
        match self {
            Self::Counter { .. } => Ok(crate::py::add(a, b)),
            Self::Counts { .. } => scalar::counts(a, b),
            Self::Window {
                bucket_seconds,
                keep,
                ..
            } => scalar::window(a, b, *bucket_seconds, *keep),
            Self::Earliest { .. } => Ok(crate::py::low(a, b)),
            Self::Latest { .. } => Ok(crate::py::high(a, b)),
            Self::Last { .. } => Ok(scalar::last(a, b)),
            Self::LastByKey { .. } => scalar::last_by_key(a, b),
            Self::Stats { .. } => scalar::stats(a, b),
            Self::StatsByKey { k, .. } => collections::stats_by_key(a, b, *k),
            Self::TopK { k, .. } => collections::top_k(a, b, *k),
            Self::Distinct { limit, .. } => collections::distinct(a, b, *limit),
            Self::Links { n, stats, .. } => links::links(a, b, *n, *stats),
            Self::EarliestByKey { .. }
            | Self::KeyedSet { .. }
            | Self::BucketsByKey { .. }
            | Self::OutcomesByKey { .. }
            | Self::EventIds { .. }
            | Self::Recent { .. } => self.merge_keyed(a, b),
            Self::OpenEntries {
                n,
                keep_seconds,
                closed_keep_seconds,
                closed_n,
                ..
            } => collections::open_entries(
                a,
                b,
                *n,
                (*keep_seconds, *closed_keep_seconds, *closed_n),
            ),
            Self::Computed { .. } => Ok(b.clone()),
        }
    }

    /// The derived view, e.g. a count instead of the members.
    pub fn read(&self, value: &Value) -> Result<Value, String> {
        match self {
            Self::Last { .. } => Ok(value.get(1).cloned().unwrap_or(Value::Null)),
            Self::LastByKey { .. } | Self::EarliestByKey { .. } => {
                Ok(scalar::read_last_by_key(value))
            }
            Self::KeyedSet { .. } => Ok(keyed::read_keyed_set(value)),
            Self::Recent { by_id: true, .. } => Ok(history::read_recent_by_id(value)),
            Self::Stats { scale, .. } => Ok(scalar::read_stats(value, *scale)),
            Self::StatsByKey { .. } => Ok(collections::read_stats_by_key(value)),
            Self::TopK { .. } => Ok(collections::read_top_k(value)),
            Self::Distinct { .. } => collections::read_distinct(value),
            Self::OpenEntries { .. } => Ok(value.get("open").cloned().unwrap_or(Value::Null)),
            _ => Ok(value.clone()),
        }
    }
}
