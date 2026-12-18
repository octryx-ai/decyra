//! What a step of the block `profile_stats` declares, read at load time: the
//! specs with their profile path, op and arguments. Every problem is a
//! load-time error that names the spec. The arguments that may be
//! expressions (`key`, `value`) stay raw until the step's tables are
//! dropped, then become templates.

use decyra_sdk::contract::ValueType;
use decyra_sdk::{CompileCx, Template};
use serde_json::Value;

use super::args::{count, key, number, text, texts, value};
use crate::fields::plan::{Path, only, path};
use crate::json;
use crate::tables::Fallible;

/// The ops, in the order of the documentation.
const OPS: [&str; 12] = [
    "known",
    "windowSum",
    "distinct",
    "rate",
    "since",
    "age",
    "zscore",
    "lookup",
    "count",
    "number",
    "share",
    "countShare",
];

/// One spec of the step's `specs`; `A` is the form of its expression
/// arguments (raw at load time, a template afterwards).
pub(crate) struct Spec<A> {
    pub name: String,
    pub profile: Path,
    pub op: Op<A>,
}

/// A spec with its arguments compiled.
pub(crate) type Compiled = Spec<Template>;

/// What a spec computes.
pub(crate) enum Op<A> {
    /// The profile is there.
    Known,
    /// `window` of the profile module.
    WindowSum { field: String, seconds: f64 },
    /// `distinct_count` of the profile module.
    Distinct { field: String },
    /// `rate` of the profile module for `key` and the names `of`.
    Rate {
        field: String,
        key: A,
        of: Vec<String>,
    },
    /// `since`: seconds since the field's timestamp.
    Since { field: String },
    /// `age`: days since the field's timestamp.
    Age { field: String },
    /// `zscore` of `value` against the field's stats.
    Zscore { field: String, value: A },
    /// The field's value at `key`, the first `key_left` characters of a
    /// truncated partner key, element `index` of a list value.
    Lookup {
        field: String,
        key: A,
        key_left: Option<usize>,
        index: Option<usize>,
    },
    /// The field's number.
    Count { field: String },
    /// Python's `float()` of the field (`number` of the profile module).
    Number { field: String },
    /// `share` of the profile module: `value`'s share in a top-k field.
    Share { field: String, value: A },
    /// `count_share`: `value`'s share in a record of counts.
    CountShare { field: String, value: A },
}

impl<A> Op<A> {
    /// The profile field the op reads; `known` reads none.
    pub fn field(&self) -> Option<&str> {
        match self {
            Self::Known => None,
            Self::WindowSum { field, .. }
            | Self::Distinct { field }
            | Self::Rate { field, .. }
            | Self::Since { field }
            | Self::Age { field }
            | Self::Zscore { field, .. }
            | Self::Lookup { field, .. }
            | Self::Count { field }
            | Self::Number { field }
            | Self::Share { field, .. }
            | Self::CountShare { field, .. } => Some(field),
        }
    }

    /// The same op with its expression arguments mapped.
    pub fn map<B>(&self, mut f: impl FnMut(&A) -> Fallible<B>) -> Fallible<Op<B>> {
        if let Some(op) = self.plain() {
            return Ok(op);
        }
        Ok(match self {
            Self::Rate { field, key, of } => Op::Rate {
                field: field.clone(),
                key: f(key)?,
                of: of.clone(),
            },
            Self::Zscore { field, value } => Op::Zscore {
                field: field.clone(),
                value: f(value)?,
            },
            Self::Lookup {
                field,
                key,
                key_left,
                index,
            } => Op::Lookup {
                field: field.clone(),
                key: f(key)?,
                key_left: *key_left,
                index: *index,
            },
            Self::Share { field, value } => Op::Share {
                field: field.clone(),
                value: f(value)?,
            },
            Self::CountShare { field, value } => Op::CountShare {
                field: field.clone(),
                value: f(value)?,
            },
            _ => return Err("an op without expressions is mapped as plain".into()),
        })
    }

    /// An op without expression arguments, copied; `None` for the others.
    fn plain<B>(&self) -> Option<Op<B>> {
        let field = || self.field().unwrap_or_default().to_owned();
        Some(match self {
            Self::Known => Op::Known,
            Self::WindowSum { seconds, .. } => Op::WindowSum {
                field: field(),
                seconds: *seconds,
            },
            Self::Distinct { .. } => Op::Distinct { field: field() },
            Self::Since { .. } => Op::Since { field: field() },
            Self::Age { .. } => Op::Age { field: field() },
            Self::Count { .. } => Op::Count { field: field() },
            Self::Number { .. } => Op::Number { field: field() },
            _ => return None,
        })
    }
}

/// The specs of `value` (a list or a table reference).
pub(crate) fn specs(v: &Value) -> Fallible<Vec<Spec<Value>>> {
    (json::list(v)?.iter().enumerate())
        .map(|(i, item)| {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("?");
            spec(item).map_err(|e| format!("spec {i} '{name}': {e}"))
        })
        .collect()
}

/// The specs with their expression arguments compiled.
pub(crate) fn compiled(specs: &[Spec<Value>], cx: &mut CompileCx<'_>) -> Fallible<Vec<Compiled>> {
    specs
        .iter()
        .map(|spec| {
            Ok(Spec {
                name: spec.name.clone(),
                profile: spec.profile.clone(),
                op: spec.op.map(|arg| cx.template(arg))?,
            })
        })
        .collect()
}

fn spec(v: &Value) -> Fallible<Spec<Value>> {
    if !v.is_object() {
        return Err(format!("expected a record, found {}", ValueType::of(v)));
    }
    Ok(Spec {
        name: text(v, "name")?,
        profile: path(v.get("profile").ok_or("needs 'profile'")?)
            .map_err(|e| format!("'profile': {e}"))?,
        op: op_of(&text(v, "op")?, v)?,
    })
}

fn op_of(op: &str, v: &Value) -> Fallible<Op<Value>> {
    only(v, keys_of(op)?, &format!("op '{op}'"))?;
    if op == "known" {
        return Ok(Op::Known);
    }
    let field = text(v, "field")?;
    Ok(match op {
        "windowSum" => Op::WindowSum {
            field,
            seconds: number(v, "seconds")?,
        },
        "distinct" => Op::Distinct { field },
        "rate" => Op::Rate {
            field,
            key: key(v, "key")?,
            of: texts(v, "of")?,
        },
        "since" => Op::Since { field },
        "age" => Op::Age { field },
        "zscore" => Op::Zscore {
            field,
            value: value(v, "value")?,
        },
        "lookup" => Op::Lookup {
            field,
            key: key(v, "key")?,
            key_left: count(v, "keyLeft")?,
            index: count(v, "index")?,
        },
        "count" => Op::Count { field },
        "number" => Op::Number { field },
        "share" => Op::Share {
            field,
            value: key(v, "value")?,
        },
        "countShare" => Op::CountShare {
            field,
            value: key(v, "value")?,
        },
        _ => return Err(unknown(op)),
    })
}

/// The keys a spec of this op may have.
fn keys_of(op: &str) -> Fallible<&'static [&'static str]> {
    Ok(match op {
        "known" => &["name", "profile", "op"],
        "windowSum" => &["name", "profile", "op", "field", "seconds"],
        "distinct" | "since" | "age" | "count" | "number" => &["name", "profile", "op", "field"],
        "rate" => &["name", "profile", "op", "field", "key", "of"],
        "zscore" | "share" | "countShare" => &["name", "profile", "op", "field", "value"],
        "lookup" => &["name", "profile", "op", "field", "key", "keyLeft", "index"],
        _ => return Err(unknown(op)),
    })
}

fn unknown(op: &str) -> String {
    format!("unknown op '{op}'; expected one of [{}]", OPS.join(", "))
}
