//! The parts of an `XGBoost` booster document the evaluator reads, as typed
//! serde structures: JSON and UBJSON deserialize straight into them, so no
//! value tree of the whole document is built (for a 28 MB booster that tree
//! took most of the peak memory). Everything else is skipped while reading.
//! Values are read as leniently as the evaluator always did: numbers as
//! `f64` then `f32`, anything else in a number list as NaN; texts also from
//! numbers; `default_left` as `1` or `true`.

use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, SeqAccess, Visitor};

#[derive(Deserialize)]
pub(crate) struct Document {
    #[serde(default)]
    pub learner: Learner,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Learner {
    pub objective: Named,
    pub gradient_booster: GradientBooster,
    #[serde(rename = "learner_model_param")]
    pub model_param: ModelParams,
    pub feature_names: Option<Vec<Text>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Named {
    pub name: Option<Text>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct GradientBooster {
    pub name: Option<Text>,
    pub model: Option<Model>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct ModelParams {
    pub num_class: Option<Text>,
    pub num_target: Option<Text>,
    pub num_feature: Option<Text>,
    pub base_score: Option<Text>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Model {
    pub trees: Option<Vec<RawTree>>,
    pub iteration_indptr: Option<Vec<Int>>,
    pub gbtree_model_param: TreeParams,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct TreeParams {
    pub num_parallel_tree: Option<Text>,
}

/// One tree's node arrays; the ones the evaluator does not use are skipped.
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct RawTree {
    pub left_children: Option<Vec<Int>>,
    pub right_children: Option<Vec<Int>>,
    pub split_indices: Option<Vec<Int>>,
    pub split_conditions: Option<Vec<Float>>,
    pub default_left: Option<Vec<Flag>>,
    pub sum_hessian: Option<Vec<Float>>,
    pub split_type: Option<Vec<Int>>,
}

/// A text, or any other scalar as JSON would print it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Text(pub String);

/// An integer, or `None` for anything else (reported where it matters).
#[derive(Clone, Copy)]
pub(crate) struct Int(pub Option<i64>);

/// A number as `f32` the way `XGBoost` stores it; anything else is NaN.
#[derive(Clone, Copy)]
pub(crate) struct Float(pub f32);

/// `1` or `true`.
#[derive(Clone, Copy)]
pub(crate) struct Flag(pub bool);

/// What a scalar was: the visitors below share it.
enum Scalar {
    Int(i64),
    Float(f64),
    Text(String),
    Bool(bool),
    Null,
    Other,
}

struct ScalarVisitor;

impl<'de> Visitor<'de> for ScalarVisitor {
    type Value = Scalar;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a scalar")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Scalar, E> {
        Ok(Scalar::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Scalar, E> {
        Ok(Scalar::Int(v))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Scalar, E> {
        #[allow(clippy::cast_precision_loss)]
        Ok(i64::try_from(v).map_or(Scalar::Float(v as f64), Scalar::Int))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Scalar, E> {
        Ok(Scalar::Float(v))
    }
    fn visit_str<E>(self, v: &str) -> Result<Scalar, E> {
        Ok(Scalar::Text(v.to_owned()))
    }
    fn visit_string<E>(self, v: String) -> Result<Scalar, E> {
        Ok(Scalar::Text(v))
    }
    fn visit_unit<E>(self) -> Result<Scalar, E> {
        Ok(Scalar::Null)
    }
    fn visit_none<E>(self) -> Result<Scalar, E> {
        Ok(Scalar::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Scalar, A::Error> {
        while seq.next_element::<de::IgnoredAny>()?.is_some() {}
        Ok(Scalar::Other)
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Scalar, A::Error> {
        while map
            .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
            .is_some()
        {}
        Ok(Scalar::Other)
    }
}

fn scalar<'de, D: Deserializer<'de>>(d: D) -> Result<Scalar, D::Error> {
    d.deserialize_any(ScalarVisitor)
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Text(match scalar(d)? {
            Scalar::Text(s) => s,
            Scalar::Int(i) => i.to_string(),
            Scalar::Float(f) => {
                serde_json::Number::from_f64(f).map_or("null".into(), |n| n.to_string())
            }
            Scalar::Bool(b) => b.to_string(),
            Scalar::Null => "null".into(),
            Scalar::Other => String::new(),
        }))
    }
}

impl<'de> Deserialize<'de> for Int {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Int(match scalar(d)? {
            Scalar::Int(i) => Some(i),
            _ => None,
        }))
    }
}

impl<'de> Deserialize<'de> for Float {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Float(match scalar(d)? {
            Scalar::Int(i) => i as f64 as f32,
            Scalar::Float(f) => f as f32,
            _ => f32::NAN,
        }))
    }
}

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Flag(matches!(
            scalar(d)?,
            Scalar::Int(1) | Scalar::Bool(true)
        )))
    }
}
