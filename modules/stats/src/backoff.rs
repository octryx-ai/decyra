//! Back-off smoothing over count tables: the probability of an observation
//! in a chain of contexts from general to specific,
//!
//! ```text
//! p_0 = (n_b + 1) / nk
//! p_l = (n_{c_l, b} + alpha p_{l-1}) / (N_{c_l} + alpha)
//! ```
//!
//! Table `#{g, vocab, has_vocab, levels, nk}`: `g` counts per observation,
//! `vocab` the known observations (used when `has_vocab`; others count as
//! "UNK"), `levels` one `[N_c by context key, n_{c,b} by context key + bsep +
//! observation]` pair per context level, `nk` = N + K. The context key of
//! level l joins the chain's first l + 1 values with `sep`. Missing counts are
//! 0. In float64, in this order.

use decyra_sdk::Table;
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, ImmutableString};

pub(crate) struct Keys<'a> {
    pub sep: &'a str,
    pub bsep: &'a str,
}

pub(crate) fn probability(
    table: &Table,
    obs: &str,
    chain: &Array,
    alpha: FLOAT,
    keys: &Keys<'_>,
) -> Result<FLOAT, Box<EvalAltResult>> {
    let known = |name: &str| -> Result<Table, Box<EvalAltResult>> {
        table
            .get(name)
            .try_cast::<Table>()
            .ok_or_else(|| format!("backoff: no table '{name}'").into())
    };
    let vocab_used = table.get("has_vocab").as_bool().unwrap_or(false);
    let unknown =
        vocab_used && !known("vocab")?.contains(&Dynamic::from(ImmutableString::from(obs)));
    let o = if unknown { "UNK" } else { obs };
    let nk = number(&table.get("nk"));
    let mut p = (count(&known("g")?, o) + 1.0) / nk;
    let levels = known("levels")?;
    let mut context = String::new();
    for (level, value) in chain.iter().enumerate() {
        let Some(pair) = levels.at(i64::try_from(level).unwrap_or(i64::MAX)) else {
            break;
        };
        let pair = pair
            .try_cast::<Table>()
            .ok_or("backoff: a level is not a pair of tables")?;
        let part = value.to_string();
        if level > 0 {
            context.push_str(keys.sep);
        }
        context.push_str(&part);
        let totals = cast(pair.at(0))?;
        let joint = cast(pair.at(1))?;
        let n_cb = count(&joint, &format!("{context}{}{o}", keys.bsep));
        p = (n_cb + alpha * p) / (count(&totals, &context) + alpha);
    }
    Ok(p)
}

fn cast(value: Option<Dynamic>) -> Result<Table, Box<EvalAltResult>> {
    value
        .and_then(Dynamic::try_cast::<Table>)
        .ok_or_else(|| "backoff: a level is not a pair of tables".into())
}

fn count(counts: &Table, key: &str) -> FLOAT {
    let value = counts.get(key);
    if value.is_unit() { 0.0 } else { number(&value) }
}

#[allow(clippy::cast_precision_loss)]
fn number(x: &Dynamic) -> FLOAT {
    x.as_float()
        .or_else(|_| x.as_int().map(|i| i as FLOAT))
        .unwrap_or(FLOAT::NAN)
}
