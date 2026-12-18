//! Where a feed's numbers come from: an expression, a literal or a value
//! reference. A reference with a list position (`profile.0.value.recent`,
//! the first key of a `profile_read`) is read up to the position as an
//! expression; the rest is walked here, so a missing list item or a
//! `null` on the way (a missing profile's `value`) reads as `()` and
//! becomes `missing`, not an error. Rhai's `?[` is not enough: it skips
//! `()` but a position past the end of a list (or table) stays an error.

use decyra_sdk::{CompileCx, Eval, Template};
use rhai::Dynamic;
use serde_json::Value;

use crate::feed::{is_index, reference};
use crate::read;

pub(crate) struct Source {
    root: Template,
    path: Vec<Segment>,
}

enum Segment {
    Field(String),
    Index(usize),
}

impl Source {
    pub(crate) fn compile(cx: &mut CompileCx<'_>, value: &Value) -> Result<Self, String> {
        let whole = reference(value)?;
        let plain = value.as_str().filter(|text| !text.contains("${"));
        let Some((root, rest)) = plain.and_then(split) else {
            return Ok(Self {
                root: cx.template(&whole)?,
                path: Vec::new(),
            });
        };
        let path = (rest.split('.'))
            .map(|part| match part.parse::<usize>() {
                Ok(i) if is_index(part) => Ok(Segment::Index(i)),
                Err(_) if is_index(part) => {
                    Err(format!("value: list position '{part}' is too large"))
                }
                _ => Ok(Segment::Field(part.to_owned())),
            })
            .collect::<Result<_, _>>()?;
        let root = cx.template(&reference(&Value::String(root.to_owned()))?)?;
        Ok(Self { root, path })
    }

    pub(crate) fn read(&self, ev: &mut Eval<'_>) -> Result<Dynamic, String> {
        let mut value = ev.value(&self.root)?;
        for segment in &self.path {
            if value.is_unit() {
                break;
            }
            value = match segment {
                Segment::Field(name) => read::field(&value, name)?,
                Segment::Index(i) => read::at(&value, *i)?,
            };
        }
        Ok(value)
    }
}

/// `a.b.0.c` → (`a.b`, `0.c`): up to the first list position and the rest;
/// `None` without a position (or with one at the root).
fn split(text: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    for (i, part) in text.split('.').enumerate() {
        if i > 0 && is_index(part) {
            return Some((&text[..offset - 1], &text[offset..]));
        }
        offset += part.len() + 1;
    }
    None
}
