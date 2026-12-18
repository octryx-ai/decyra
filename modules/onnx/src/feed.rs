//! How each model input is filled, resolved once when the bundle loads:
//! from a value (a number, a list, a record's fields), from a list as a
//! fixed-length sequence, or as the mask or item count of a sequence.
//! Sizes are checked here against the declared shapes, so a call only
//! checks what depends on the event (the length of a list, a record's
//! numbers).

use std::collections::BTreeMap;

use decyra_sdk::CompileCx;
use serde_json::Value;

use crate::config::{DType, InputConfig, Items, Pad};
use crate::value::Source;

/// One model input, in model order.
pub(crate) struct Feed {
    pub name: String,
    pub dtype: DType,
    pub shape: Vec<usize>,
    /// Elements of the tensor.
    pub len: usize,
    pub fill: Fill,
}

pub(crate) enum Fill {
    Value {
        value: Source,
        fields: Option<Vec<String>>,
        missing: f64,
    },
    Sequence(Box<Sequence>),
    /// The mask of the sequence feed at this index.
    Mask(usize),
    /// The item count of the sequence feed at this index.
    Count(usize),
}

pub(crate) struct Sequence {
    pub value: Source,
    pub fields: Option<Vec<String>>,
    pub missing: f64,
    pub length: usize,
    /// Numbers per item.
    pub width: usize,
    pub items: Items,
    pub pad: Pad,
    pub pad_value: f64,
}

/// The feeds of `inputs` in model `order`.
pub(crate) fn compile(
    cx: &mut CompileCx<'_>,
    mut inputs: BTreeMap<String, InputConfig>,
    order: &[String],
) -> Result<Vec<Feed>, String> {
    let derived = derived(&inputs, order)?;
    let mut feeds = Vec::with_capacity(order.len());
    for name in order {
        let input = inputs.remove(name).ok_or("an input is declared twice")?;
        let len = input.shape.iter().product();
        let at = |e: String| format!("input '{name}': {e}");
        let fill = match derived.get(name) {
            Some(&(target, mask, length)) => {
                derived_fill(&input, len, (target, mask, length)).map_err(at)?
            }
            None => value_fill(cx, input.value.as_ref(), &input, len).map_err(at)?,
        };
        feeds.push(Feed {
            name: name.clone(),
            dtype: input.dtype,
            shape: input.shape,
            len,
            fill,
        });
    }
    Ok(feeds)
}

/// An input a sequence fills: the index of the sequence feed, whether it
/// is the mask (else the count), the sequence length.
type Derived = (usize, bool, usize);

fn derived(
    inputs: &BTreeMap<String, InputConfig>,
    order: &[String],
) -> Result<BTreeMap<String, Derived>, String> {
    let mut derived = BTreeMap::new();
    for (name, input) in inputs {
        let Some(sequence) = &input.sequence else {
            continue;
        };
        let index = order.iter().position(|n| n == name).unwrap_or_default();
        for (target, mask) in [(&sequence.mask, true), (&sequence.count, false)] {
            let Some(target) = target.as_deref() else {
                continue;
            };
            let declared = inputs.get(target).is_some_and(|i| i.sequence.is_none());
            if !declared
                || derived
                    .insert(target.to_owned(), (index, mask, sequence.length))
                    .is_some()
            {
                return Err(format!(
                    "input '{name}': '{target}' must be another declared input, filled once"
                ));
            }
        }
    }
    Ok(derived)
}

fn derived_fill(input: &InputConfig, len: usize, derived: Derived) -> Result<Fill, String> {
    let (target, mask, length) = derived;
    if input.value.is_some() || input.fields.is_some() {
        return Err("a sequence fills it; give no value or fields".into());
    }
    let want = if mask { length } else { 1 };
    if len != want {
        return Err(format!("has {len} elements, the sequence fills {want}"));
    }
    Ok(if mask {
        Fill::Mask(target)
    } else {
        Fill::Count(target)
    })
}

fn value_fill(
    cx: &mut CompileCx<'_>,
    value: Option<&Value>,
    input: &InputConfig,
    len: usize,
) -> Result<Fill, String> {
    let value = Source::compile(cx, value.ok_or("needs a value")?)?;
    let missing = input.missing.unwrap_or(f64::NAN);
    let fields = input.fields.clone();
    let Some(sequence) = &input.sequence else {
        if let Some(fields) = &fields
            && fields.len() != len
        {
            return Err(format!("{} fields for {len} elements", fields.len()));
        }
        return Ok(Fill::Value {
            value,
            fields,
            missing,
        });
    };
    let length = sequence.length;
    let width = fields.as_ref().map_or(len / length.max(1), Vec::len);
    if length == 0 || length * width != len {
        return Err(format!(
            "a sequence of {length} items with {width} numbers each does not fill {len} elements"
        ));
    }
    Ok(Fill::Sequence(Box::new(Sequence {
        value,
        fields,
        missing,
        length,
        width,
        items: sequence.items,
        pad: sequence.pad,
        pad_value: sequence.pad_value,
    })))
}

/// A plain value reference (`history.recent`, `event.size`) as the
/// expression that reads it; expressions and literals stay as they are. A
/// number is a list position, as the catalog names it (`profile.0.value`).
pub(crate) fn reference(value: &Value) -> Result<Value, String> {
    let Value::String(text) = value else {
        return Ok(value.clone());
    };
    if text.contains("${") {
        return Ok(value.clone());
    }
    let valid = !text.is_empty()
        && text.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    if !valid {
        return Err(format!(
            "value: expected a reference like `history.recent`, an expression or a number, found '{text}'"
        ));
    }
    let mut parts = text.split('.');
    let root = parts.next().unwrap_or_default();
    let mut path = if matches!(root, "event" | "meta" | "nodes") {
        root.to_owned()
    } else {
        format!("nodes.{root}")
    };
    for part in parts {
        if is_index(part) {
            path.push('[');
            path.push_str(part);
            path.push(']');
        } else {
            path.push('.');
            path.push_str(part);
        }
    }
    Ok(Value::String(format!("${{{path}}}")))
}

pub(crate) fn is_index(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}
