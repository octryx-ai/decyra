//! Function packs: text (with regular expressions), more math, dates on
//! epoch seconds (`UTC`), sequences, matrix lookups and records with
//! computed keys. Registry entries:
//! `registry/packs/`. Every function names itself in its errors; blank
//! arguments are errors unless the entry says otherwise.
// Rhai passes registered arguments by value; borrowing is not an option.
#![allow(clippy::needless_pass_by_value)]

mod date;
mod dates;
mod encode;
mod formats;
mod ip;
mod lists;
mod math;
mod pick;
mod profile_rows;
mod records;
mod regex;
mod text;

use decyra_values::matrix::Matrix;
use rhai::{Array, Dynamic, Engine, EvalAltResult, FLOAT, INT, ImmutableString};

use crate::numbers::Num;
use crate::runtime::{fail, kind};

type Res<T> = Result<T, Box<EvalAltResult>>;

pub fn register(engine: &mut Engine) {
    text::register(engine);
    regex::register(engine);
    math::register(engine);
    date::register(engine);
    dates::register(engine);
    encode::register(engine);
    formats::register(engine);
    lists::register(engine);
    records::register(engine);
    pick::register(engine);
    profile_rows::register(engine);
}

fn text_of(x: &Dynamic, what: &str) -> Res<ImmutableString> {
    x.read_lock::<ImmutableString>().map_or_else(
        || fail(&format!("{what} needs text, got {}", kind(x))),
        |s| Ok(s.clone()),
    )
}

fn number(x: &Dynamic, what: &str) -> Res<FLOAT> {
    Ok(Num::of(x, what)?.float())
}

/// A whole number of characters, positions or items (truncated).
#[allow(clippy::cast_possible_truncation)]
fn whole(x: &Dynamic, what: &str) -> Res<INT> {
    let f = number(x, what)?;
    if !f.is_finite() {
        return fail(&format!("{what} needs a finite number"));
    }
    Ok(f.trunc() as INT)
}

fn count(n: INT) -> usize {
    usize::try_from(n.max(0)).unwrap_or(usize::MAX)
}

fn int(n: usize) -> INT {
    INT::try_from(n).unwrap_or(INT::MAX)
}

/// A finite float result, or the function's error.
fn finite(x: FLOAT, what: &str) -> Res<FLOAT> {
    if x.is_finite() {
        Ok(x)
    } else {
        fail(&format!("{what}: the result is not a finite number"))
    }
}

fn list(x: &Dynamic, what: &str) -> Res<Array> {
    decyra_values::as_array(x).map_or_else(
        || fail(&format!("{what} needs a list, got {}", kind(x))),
        Ok,
    )
}

fn matrix(x: &Dynamic, what: &str) -> Res<Matrix> {
    x.read_lock::<Matrix>().map_or_else(
        || fail(&format!("{what} needs a matrix, got {}", kind(x))),
        |m| Ok(m.clone()),
    )
}

fn column(m: &Matrix, name: &Dynamic, what: &str) -> Res<usize> {
    Ok(m.spec().column(&text_of(name, what)?)?)
}
