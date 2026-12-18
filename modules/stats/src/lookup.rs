//! Scores from two-level lookup tables, one table per component:
//! `table[context][1][observation]`, else the context's default
//! `table[context][0]`. Keys are integers (written as text in the data).
//!
//! `score_lookup(tables, comps, no_observation, unknown_context)`: for each
//! component `[context, observation]` (-1 = none) the score; without an
//! observation `no_observation`, without or with an unknown context
//! `unknown_context`.

use decyra_sdk::Table;
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut rhai::Engine) {
    engine.register_fn(
        "score_lookup",
        |tables: Table, comps: Array, no_obs: FLOAT, unknown: FLOAT| {
            scores(&tables, &comps, no_obs, unknown)
        },
    );
}

fn scores(tables: &Table, comps: &Array, no_obs: FLOAT, unknown: FLOAT) -> Fallible<Array> {
    if tables.len() != comps.len() {
        return Err(format!(
            "score_lookup: {} tables and {} components",
            tables.len(),
            comps.len()
        )
        .into());
    }
    comps
        .iter()
        .enumerate()
        .map(|(i, comp)| {
            let pair = decyra_sdk::as_array(comp)
                .ok_or("score_lookup: a component is not [context, observation]")?;
            let key = |k: usize| {
                pair.get(k)
                    .and_then(|v| v.as_int().ok())
                    .ok_or("score_lookup: keys must be integers")
            };
            let (context, observation) = (key(0)?, key(1)?);
            let table = tables
                .at(INT::try_from(i).unwrap_or(INT::MAX))
                .and_then(Dynamic::try_cast::<Table>);
            Ok(Dynamic::from_float(score(
                table.as_ref(),
                context,
                observation,
                no_obs,
                unknown,
            )))
        })
        .collect()
}

fn score(
    table: Option<&Table>,
    context: INT,
    observation: INT,
    no_obs: FLOAT,
    unknown: FLOAT,
) -> FLOAT {
    if observation == -1 {
        return no_obs;
    }
    if context == -1 {
        return unknown;
    }
    let Some(entry) = table.and_then(|t| t.get(&context.to_string()).try_cast::<Table>()) else {
        return unknown;
    };
    let by_obs = entry.at(1).and_then(Dynamic::try_cast::<Table>);
    let hit = by_obs
        .map(|t| t.get(&observation.to_string()))
        .filter(|v| !v.is_unit());
    hit.or_else(|| entry.at(0))
        .map_or(unknown, |v| crate::number(&v))
}
