//! How a prediction is explained: per feature contributions (`TreeSHAP` or
//! Saabas), optionally summed into groups by feature-name prefix (each with
//! its strongest member), ranked and cut to the strongest few. Rounding is
//! Python's `round(x, n)`, so texts and hashes match a Python reference.

use serde::Deserialize;
use serde_json::{Value, json};

/// `explain: 5` (the five largest `TreeSHAP` contributions) or the options.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub(crate) enum Explain {
    Top(usize),
    With(Options),
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Options {
    #[serde(default)]
    pub method: Method,
    pub top: usize,
    #[serde(default)]
    pub rank: Rank,
    /// Checked in this order: a feature belongs to the first group with a
    /// prefix it starts with. A group's members are summed.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Round contributions to this many decimals, as Python's `round(x, n)`.
    pub round_digits: Option<u8>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Group {
    /// The name in the output.
    pub group: String,
    /// Feature-name prefixes.
    pub prefixes: Vec<String>,
}

#[derive(Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Method {
    #[default]
    Shap,
    Saabas,
}

#[derive(Clone, Copy, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Rank {
    /// Largest first.
    #[default]
    Largest,
    /// Only those that raise the prediction, largest first.
    Positive,
    /// By size regardless of sign.
    Absolute,
}

impl Rank {
    /// What ranks first is largest; `-0.0` and `0.0` tie, as in Python.
    fn key(self, contribution: f64) -> f64 {
        match self {
            Self::Absolute => contribution.abs(),
            Self::Largest | Self::Positive => contribution + 0.0,
        }
    }
}

impl Explain {
    pub fn options(self) -> Options {
        match self {
            Self::Top(top) => Options {
                method: Method::Shap,
                top,
                rank: Rank::Largest,
                groups: Vec::new(),
                round_digits: None,
            },
            Self::With(options) => options,
        }
    }
}

/// A contribution and its entry (without the contribution yet).
type Entry = (f64, Value);

/// The strongest contributions: `[{feature, value, contribution}]`, or for
/// a group `{group, contribution, top: {feature, value, contribution}}`.
pub(crate) fn strongest(names: &[String], row: &[f64], phi: &[f32], options: &Options) -> Value {
    let mut entries = entries(names, row, phi, options);
    if let Rank::Positive = options.rank {
        entries.retain(|(c, _)| *c > 0.0);
    }
    entries.sort_by(|a, b| options.rank.key(b.0).total_cmp(&options.rank.key(a.0)));
    let top = entries.into_iter().take(options.top);
    Value::Array(top.map(|(c, entry)| finish(c, entry, options)).collect())
}

/// Features outside every group in feature order, then the groups in their
/// order (a group without members is left out); a stable sort ranks them.
fn entries(names: &[String], row: &[f64], phi: &[f32], options: &Options) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut groups: Vec<(f64, Option<Entry>)> = vec![(0.0, None); options.groups.len()];
    for (i, &x) in row.iter().enumerate() {
        let feature = names.get(i).cloned().unwrap_or_else(|| format!("f{i}"));
        let value = if x.is_nan() { Value::Null } else { json!(x) };
        let group = (options.groups.iter())
            .position(|g| g.prefixes.iter().any(|p| feature.starts_with(p.as_str())));
        let entry = (
            f64::from(phi[i]),
            json!({"feature": feature, "value": value}),
        );
        match group {
            Some(g) => add(&mut groups[g], entry, options.rank),
            None => entries.push(entry),
        }
    }
    for (group, (sum, top)) in options.groups.iter().zip(groups) {
        if let Some((contribution, top)) = top {
            let top = finish(contribution, top, options);
            entries.push((sum, json!({"group": group.group, "top": top})));
        }
    }
    entries
}

/// A member into its group: summed in feature order; the strongest member
/// is kept, the first on a tie.
fn add(group: &mut (f64, Option<Entry>), member: Entry, rank: Rank) {
    group.0 += member.0;
    if (group.1.as_ref()).is_none_or(|(c, _)| rank.key(member.0) > rank.key(*c)) {
        group.1 = Some(member);
    }
}

/// The entry with its contribution, rounded if asked.
fn finish(contribution: f64, mut entry: Value, options: &Options) -> Value {
    let rounded = options
        .round_digits
        .map_or(contribution, |digits| py_round(contribution, digits));
    entry["contribution"] = json!(rounded);
    entry
}

/// Python's `round(x, n)`: the text with n decimals, correctly rounded from
/// the exact binary value (ties to even), read back.
fn py_round(x: f64, digits: u8) -> f64 {
    format!("{x:.*}", usize::from(digits)).parse().unwrap_or(x)
}
