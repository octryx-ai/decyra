//! Tail surprise against quantile tables and group reductions, numpy's
//! semantics, for fusing many expert values at once.
//!
//! - `tail_surprise(tables, xs)` / `tail_surprise(tables, index, xs)`: for
//!   each `x` (with table `tables[index[i]]`, else `tables[i]`), a table
//!   `[grid, p]` with ascending `grid`: `i` = number of grid values `<= x`;
//!   0 when `i == 0`, else `-log1p(-p[i - 1])`. NaN for NaN `x` or a missing
//!   table.
//! - `group_nanmax(values, groups)` / `group_nanmean(values, groups)`: for
//!   each group (a list of indices into `values`) numpy's `nanmax` (NaN if
//!   all NaN) or `nanmean` (NaN as 0 in numpy's pairwise sum, divided by the
//!   count of the others; NaN if none).

use decyra_sdk::Table;
use rhai::{Array, Dynamic, EvalAltResult, FLOAT, INT};

type Fallible<T> = Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn("tail_surprise", |tables: Table, xs: Array| {
            surprise(&tables, None, &xs)
        })
        .register_fn(
            "tail_surprise",
            |tables: Table, index: Dynamic, xs: Array| surprise(&tables, Some(&index), &xs),
        )
        .register_fn("group_nanmax", |values: Array, groups: Dynamic| {
            groups_of(&values, &groups, nanmax)
        })
        .register_fn("group_nanmean", |values: Array, groups: Dynamic| {
            groups_of(&values, &groups, nanmean)
        });
}

fn surprise(tables: &Table, index: Option<&Dynamic>, xs: &Array) -> Fallible<Array> {
    let index = index.map(ints).transpose()?;
    xs.iter()
        .enumerate()
        .map(|(i, x)| {
            let at = index.as_ref().map_or(Ok(i), |ix| {
                ix.get(i)
                    .copied()
                    .ok_or("tail_surprise: index shorter than values")
            })?;
            let table = tables
                .at(INT::try_from(at).unwrap_or(INT::MAX))
                .and_then(Dynamic::try_cast::<Table>);
            Ok(Dynamic::from_float(
                table.map_or(Ok(FLOAT::NAN), |t| one(&t, crate::number(x)))?,
            ))
        })
        .collect()
}

fn one(table: &Table, x: FLOAT) -> Fallible<FLOAT> {
    if x.is_nan() {
        return Ok(FLOAT::NAN);
    }
    let part = |i: INT| {
        table
            .at(i)
            .and_then(Dynamic::try_cast::<Table>)
            .ok_or("tail_surprise: a table is not [grid, p]")
    };
    let (grid, p) = (part(0)?, part(1)?);
    let grid = crate::floats(&grid);
    let below = grid.partition_point(|&g| g <= x);
    if below == 0 {
        return Ok(0.0);
    }
    let p = crate::floats(&p);
    let q = p
        .get(below - 1)
        .copied()
        .ok_or("tail_surprise: p shorter than the grid")?;
    Ok(-(-q).ln_1p())
}

fn groups_of(values: &Array, groups: &Dynamic, reduce: fn(&[FLOAT]) -> FLOAT) -> Fallible<Array> {
    let values: Vec<FLOAT> = values.iter().map(crate::number).collect();
    let groups = if let Some(t) = groups.read_lock::<Table>() {
        t.values()
    } else {
        groups
            .clone()
            .into_array()
            .map_err(|t| format!("groups must be a list, not {t}"))?
    };
    groups
        .iter()
        .map(|g| {
            let members = ints(g)?;
            let picked = members
                .iter()
                .map(|&i| {
                    values
                        .get(i)
                        .copied()
                        .ok_or_else(|| format!("group index {i} out of bounds").into())
                })
                .collect::<Fallible<Vec<FLOAT>>>()?;
            Ok(Dynamic::from_float(reduce(&picked)))
        })
        .collect()
}

/// `np.nanmax`.
fn nanmax(xs: &[FLOAT]) -> FLOAT {
    xs.iter().fold(FLOAT::NAN, |m, &x| {
        if !x.is_nan() && (m.is_nan() || x > m) {
            x
        } else {
            m
        }
    })
}

/// `np.nanmean`: NaN as 0 in numpy's pairwise sum, divided by the others' count.
#[allow(clippy::cast_precision_loss)]
fn nanmean(xs: &[FLOAT]) -> FLOAT {
    let count = xs.iter().filter(|x| !x.is_nan()).count();
    if count == 0 {
        return FLOAT::NAN;
    }
    let zeroed: Vec<FLOAT> = xs
        .iter()
        .map(|&x| if x.is_nan() { 0.0 } else { x })
        .collect();
    crate::pairwise_sum(&zeroed) / count as FLOAT
}

fn ints(list: &Dynamic) -> Fallible<Vec<usize>> {
    let items = if let Some(t) = list.read_lock::<Table>() {
        t.values()
    } else {
        list.clone()
            .into_array()
            .map_err(|t| format!("expected a list of indices, not {t}"))?
    };
    items
        .iter()
        .map(|i| {
            i.as_int()
                .ok()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or_else(|| "expected indices".into())
        })
        .collect()
}
