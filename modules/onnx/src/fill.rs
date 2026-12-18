//! Per call: the numbers of every feed from the event's values, then the
//! tensors in the declared element type. Sequences keep their newest
//! `length` items, oldest first, padded to `length`.

use decyra_sdk::Eval;
use rhai::Dynamic;
use tract_onnx::prelude::{IntoTValue, TValue, TVec, Tensor};

use crate::config::{DType, Items, Pad};
use crate::feed::{Feed, Fill, Sequence};
use crate::read;

/// The input tensors of one call, in model order.
pub(crate) fn tensors(feeds: &[Feed], ev: &mut Eval<'_>) -> Result<TVec<TValue>, String> {
    let mut data: Vec<Vec<f64>> = Vec::with_capacity(feeds.len());
    let mut counts = vec![0; feeds.len()];
    for (i, feed) in feeds.iter().enumerate() {
        let mut out = Vec::with_capacity(feed.len);
        counts[i] =
            numbers(feed, ev, &mut out).map_err(|e| format!("input '{}': {e}", feed.name))?;
        data.push(out);
    }
    for (i, feed) in feeds.iter().enumerate() {
        match feed.fill {
            Fill::Mask(of) => data[i] = mask(&feeds[of], counts[of]),
            #[allow(clippy::cast_precision_loss)] // at most the sequence length
            Fill::Count(of) => data[i] = vec![counts[of] as f64],
            _ => {}
        }
    }
    (feeds.iter().zip(&data))
        .map(|(feed, numbers)| {
            tensor(feed.dtype, &feed.shape, numbers)
                .map_err(|e| format!("input '{}': {e}", feed.name))
        })
        .collect()
}

/// The numbers of a value or sequence feed into `out`; a sequence's item
/// count. Masks and counts follow from their sequence.
fn numbers(feed: &Feed, ev: &mut Eval<'_>, out: &mut Vec<f64>) -> Result<usize, String> {
    match &feed.fill {
        Fill::Value {
            value,
            fields,
            missing,
        } => {
            let value = value.read(ev)?;
            // Not there yet (a profile without the field, or no profile):
            // every element is missing, like each field of a record.
            if value.is_unit() && fields.is_none() {
                out.resize(feed.len, *missing);
                return Ok(0);
            }
            read::numbers(&value, fields.as_deref(), *missing, out)?;
            if out.len() != feed.len {
                return Err(format!("{} numbers for {} elements", out.len(), feed.len));
            }
            Ok(0)
        }
        Fill::Sequence(sequence) => sequence.fill(&sequence.value.read(ev)?, out),
        Fill::Mask(_) | Fill::Count(_) => Ok(0),
    }
}

impl Sequence {
    /// The items as `length × width` numbers into `out`; the item count.
    fn fill(&self, value: &Dynamic, out: &mut Vec<f64>) -> Result<usize, String> {
        let mut items = read::items(value)?;
        if self.items == Items::OldestFirst {
            items.drain(..items.len().saturating_sub(self.length));
        } else {
            items.truncate(self.length);
            items.reverse();
        }
        let pad = (self.length - items.len()) * self.width;
        if self.pad == Pad::Start {
            out.resize(pad, self.pad_value);
        }
        for (i, item) in items.iter().enumerate() {
            let start = out.len();
            self.item(item, out).map_err(|e| format!("item {i}: {e}"))?;
            if out.len() - start != self.width {
                return Err(format!(
                    "item {i}: {} numbers, expected {}",
                    out.len() - start,
                    self.width
                ));
            }
        }
        if self.pad == Pad::End {
            out.resize(out.len() + pad, self.pad_value);
        }
        Ok(items.len())
    }

    /// One item's numbers: a `recent` entry's payload (and time as `@t`),
    /// or the item itself.
    fn item(&self, item: &Dynamic, out: &mut Vec<f64>) -> Result<(), String> {
        let recent = self.items == Items::Recent;
        let payload = if recent {
            read::at(item, 2)?
        } else {
            item.clone()
        };
        let Some(fields) = &self.fields else {
            return read::numbers(&payload, None, self.missing, out);
        };
        for name in fields {
            let value = if recent && name == "@t" {
                read::at(item, 0)?
            } else {
                read::field(&payload, name)?
            };
            let x = read::number(&value).map_err(|e| format!("field '{name}': {e}"))?;
            out.push(x.unwrap_or(self.missing));
        }
        Ok(())
    }
}

/// 1 for an item, 0 for padding, in the sequence's layout.
fn mask(sequence: &Feed, count: usize) -> Vec<f64> {
    let Fill::Sequence(s) = &sequence.fill else {
        return Vec::new();
    };
    let (ones, zeros) = (vec![1.0; count], vec![0.0; s.length - count]);
    match s.pad {
        Pad::Start => [zeros, ones].concat(),
        Pad::End => [ones, zeros].concat(),
    }
}

/// The numbers as a tensor of `dtype`; integers must be whole numbers.
#[allow(clippy::cast_possible_truncation)] // float32 inputs round, as the model expects
fn tensor(dtype: DType, shape: &[usize], numbers: &[f64]) -> Result<TValue, String> {
    let tensor = match dtype {
        DType::Float32 => {
            let values: Vec<f32> = numbers.iter().map(|&x| x as f32).collect();
            Tensor::from_shape(shape, &values)
        }
        DType::Float64 => Tensor::from_shape(shape, numbers),
        DType::Int64 => Tensor::from_shape(shape, &integers(numbers)?),
        DType::Int32 => {
            let values = (integers(numbers)?.into_iter())
                .map(|i| i32::try_from(i).map_err(|_| format!("{i} is out of int32")))
                .collect::<Result<Vec<_>, _>>()?;
            Tensor::from_shape(shape, &values)
        }
        DType::Bool => {
            let values: Vec<bool> = numbers.iter().map(|&x| x != 0.0).collect();
            Tensor::from_shape(shape, &values)
        }
    };
    tensor
        .map(IntoTValue::into_tvalue)
        .map_err(|e| e.to_string())
}

#[allow(clippy::cast_possible_truncation)] // checked whole and in range first
fn integers(numbers: &[f64]) -> Result<Vec<i64>, String> {
    // 2^63 as a float: every whole float below it fits an i64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    (numbers.iter())
        .map(|&x| {
            if x.fract() == 0.0 && (-LIMIT..LIMIT).contains(&x) {
                Ok(x as i64)
            } else {
                Err(format!("{x} is not a whole number"))
            }
        })
        .collect()
}
