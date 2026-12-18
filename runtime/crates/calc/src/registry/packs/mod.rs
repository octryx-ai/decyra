//! Function packs: text (with regular expressions), more math, dates on
//! epoch seconds, sequences, matrix lookups, records with computed keys
//! and profile fields as matrix rows. Implementations: `packs/`.

mod date;
mod dates;
mod encode;
mod formats;
mod lists;
mod math;
mod pick;
mod profile_rows;
mod records;
mod regex;
mod rows;
mod text;
mod time;

use super::{Function, Ty, func};

const BLANK: &str = "Blank is an error.";
const M: &str = "MATRIX(RECORD(\"columns\", LIST(RECORD(\"name\", \"k\", \"type\", \"text\"), RECORD(\"name\", \"n\", \"type\", \"int\"))), LIST(LIST(\"a\", 7), LIST(\"b\", 3)))";

pub(super) fn functions() -> Vec<Function> {
    let mut all = text::functions();
    all.extend(regex::functions());
    all.extend(math::functions());
    all.extend(date::functions());
    all.extend(dates::functions());
    all.extend(encode::functions());
    all.extend(formats::functions());
    all.extend(lists::functions());
    all.extend(records::functions());
    all.extend(rows::functions());
    all.extend(pick::functions());
    all.extend(profile_rows::functions());
    all.extend(time::functions());
    all
}
