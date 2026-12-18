//! Count tables, typed: back-off tables (counts of observations per
//! context, smoothed level by level). The same operation as the script
//! function `backoff` of module `stats`.

use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::json;
use crate::tables::Fallible;

/// Counts by text key; a missing key counts 0.
pub(crate) struct Counts(FxHashMap<Box<str>, f64>);

impl Counts {
    fn parse(v: &Value) -> Fallible<Self> {
        let map = v.as_object().ok_or("counts must be a map")?;
        let count = |n: &Value| if n.is_null() { 0.0 } else { json::number(n) };
        Ok(Self(
            map.iter()
                .map(|(k, n)| (k.as_str().into(), count(n)))
                .collect(),
        ))
    }

    fn get(&self, key: &str) -> f64 {
        self.0.get(key).copied().unwrap_or(0.0)
    }
}

/// A back-off table `{g, vocab, has_vocab, levels, nk}`: global counts `g`
/// of observations (out of `nk`), an optional vocabulary (others count as
/// `UNK`), and per context level the totals and the joint counts.
pub(crate) struct Backoff {
    g: Counts,
    vocab: Option<Counts>,
    levels: Vec<(Counts, Counts)>,
    nk: f64,
}

/// How a back-off joins keys, and its smoothing weight.
pub(crate) struct Smoothing {
    pub alpha: f64,
    /// Between the parts of a context.
    pub sep: String,
    /// Between a context and an observation.
    pub bsep: String,
}

impl Backoff {
    /// The table; `None` for a table without `nk` (no data: NaN).
    pub fn parse(t: &Value) -> Fallible<Option<Self>> {
        if t.get("nk").is_none_or(Value::is_null) {
            return Ok(None);
        }
        let has_vocab = t.get("has_vocab").and_then(Value::as_bool).unwrap_or(false);
        let levels = (json::list(json::field(t, "levels")?)?.iter())
            .map(|pair| match json::list(pair)? {
                [totals, joint, ..] => Ok((Counts::parse(totals)?, Counts::parse(joint)?)),
                _ => Err("backoff: a level is not a pair of tables".to_owned()),
            })
            .collect::<Fallible<_>>()?;
        Ok(Some(Self {
            g: Counts::parse(json::field(t, "g")?)?,
            vocab: if has_vocab {
                Some(Counts::parse(json::field(t, "vocab")?)?)
            } else {
                None
            },
            levels,
            nk: json::number(json::field(t, "nk")?),
        }))
    }

    /// The back-off probability of `obs` along the context parts `chain`.
    pub fn probability(&self, obs: &str, chain: &[&str], s: &Smoothing) -> f64 {
        let unknown = self.vocab.as_ref().is_some_and(|v| !v.0.contains_key(obs));
        let o = if unknown { "UNK" } else { obs };
        let mut p = (self.g.get(o) + 1.0) / self.nk;
        let mut context = String::with_capacity(64);
        let mut key = String::with_capacity(96);
        for (level, part) in chain.iter().enumerate() {
            let Some((totals, joint)) = self.levels.get(level) else {
                break;
            };
            if level > 0 {
                context.push_str(&s.sep);
            }
            context.push_str(part);
            key.clear();
            key.push_str(&context);
            key.push_str(&s.bsep);
            key.push_str(o);
            p = (joint.get(&key) + s.alpha * p) / (totals.get(&context) + s.alpha);
        }
        p
    }
}
