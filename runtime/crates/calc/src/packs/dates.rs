//! Compatibility wrappers for the shared UTC date functions.
use super::{Res, number, text_of};
use decyra_values::DecyraValue as V;
use rhai::{Dynamic, Engine, ImmutableString};

fn format_date(time: Dynamic, pattern: Dynamic) -> Res<Dynamic> {
    let pattern = text_of(&pattern, "FORMAT_DATE: pattern")?;
    let time = (!time.is_unit())
        .then(|| number(&time, "FORMAT_DATE"))
        .transpose()?;
    Ok(crate::dates::format_date(time, &pattern)?.map_or(Dynamic::UNIT, Dynamic::from))
}

fn parse_date(text: Dynamic, pattern: Dynamic, resolve: Dynamic) -> Res<Dynamic> {
    let resolve = text_of(&resolve, "PARSE_DATE: resolve")?;
    let pattern = text_of(&pattern, "PARSE_DATE: pattern")?;
    let text = (!text.is_unit())
        .then(|| text_of(&text, "PARSE_DATE"))
        .transpose()?;
    Ok(
        match crate::dates::parse_date(text.as_deref(), &pattern, &resolve)? {
            V::Int(n) => Dynamic::from_int(n),
            V::Float(x) => Dynamic::from_float(x),
            V::Blank => Dynamic::UNIT,
            _ => return crate::runtime::fail("PARSE_DATE: invalid result type"),
        },
    )
}

/// The formula names, and for scripts `format_date(seconds, pattern)` and
/// `parse_date(text, pattern[, resolve])`, the same functions.
pub(super) fn register(engine: &mut Engine) {
    engine
        .register_fn("formula_format_date", format_date)
        .register_fn("formula_parse_date", parse_date)
        .register_fn("format_date", format_date)
        .register_fn("parse_date", parse_date)
        .register_fn("parse_date", |text: Dynamic, pattern: Dynamic| {
            parse_date(
                text,
                pattern,
                Dynamic::from(ImmutableString::from("strict")),
            )
        });
}
