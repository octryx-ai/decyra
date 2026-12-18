//! Input and output variables to their compiled form, and which input
//! terms the rules use.

use super::config::{InputVar, OutOfRange, OutputVar, Unknown};
use super::plan::{InVar, Instr, NOT, Plan, Source};
use super::shape::Shape;
use super::term;

pub fn outputs(plan: &mut Plan, outputs: &[OutputVar]) -> Result<(), String> {
    for o in outputs {
        let taken =
            || (plan.outputs.iter()).flat_map(|v| std::iter::once(&v.name).chain(&v.degrees_as));
        unique(taken(), &o.name, "output")?;
        if let Some(name) = &o.degrees_as {
            let all = taken().chain(std::iter::once(&o.name));
            unique(all, name, "output").map_err(|e| format!("degreesAs: {e}"))?;
        }
        let var = super::defuzz::output(o, plan.acts, plan.width)
            .map_err(|e| format!("output '{}': {e}", o.name))?;
        plan.acts += var.terms.len();
        plan.width += if o.defuzzify.is_degrees() {
            var.terms.len()
        } else {
            1
        };
        plan.outputs.push(var);
    }
    Ok(())
}

pub fn inputs(plan: &mut Plan, inputs: &[InputVar]) -> Result<(), String> {
    for i in inputs {
        unique(plan.inputs.iter().map(|v| &v.name), &i.name, "input")?;
        let var = input(plan, i).map_err(|e| format!("input '{}': {e}", i.name))?;
        plan.degrees += var.terms.len();
        if let Source::Field(_) = var.source {
            plan.field_vars.push(plan.inputs.len());
        }
        plan.inputs.push(var);
    }
    Ok(())
}

fn input(plan: &mut Plan, i: &InputVar) -> Result<InVar, String> {
    let source = source(plan, i)?;
    let bounds = i.range.map(range).transpose()?;
    let quantize = match (&i.quantize, bounds) {
        (None, _) => None,
        (Some(_), None) => return Err("`quantize` needs `range`".into()),
        (Some(q), Some(_)) => {
            let (c0, c1) = range(q.codes).map_err(|e| format!("codes: {e}"))?;
            Some((c0, c1, q.rounding))
        }
    };
    if let Some(c) = &i.categories {
        let twice = c.iter().enumerate().find(|(k, n)| c[..*k].contains(n));
        if c.is_empty() || twice.is_some() {
            return Err("categories must be unique and not empty".into());
        }
    }
    let (terms, shapes) = if let Source::Degrees(o) = source {
        if !i.terms.is_empty() || bounds.is_some() || i.categories.is_some() {
            return Err("reads a `degrees` output: takes its terms, no own terms or range".into());
        }
        let terms = plan.outputs[o].terms.clone();
        let shapes = vec![Shape::Direct; terms.len()];
        (terms, shapes)
    } else {
        let terms = term::with_categories(&i.terms, i.categories.as_deref());
        term::shapes(&terms, i.categories.as_deref())?
    };
    Ok(InVar {
        name: i.name.clone(),
        source,
        range: bounds,
        clamp: i.out_of_range == OutOfRange::Clamp,
        quantize,
        categories: i.categories.clone(),
        unknown: unknown(i)?,
        offset: plan.degrees,
        used: Vec::new(),
        shapes,
        terms,
    })
}

/// The index an unknown category counts as (NaN: missing).
fn unknown(i: &InputVar) -> Result<f64, String> {
    let Unknown::Default(v) = &i.unknown else {
        return Ok(f64::NAN);
    };
    let categories = i
        .categories
        .as_deref()
        .ok_or("`unknown` needs `categories`")?;
    let k = term::category(v, Some(categories)).map_err(|e| format!("unknown: {e}"))?;
    #[allow(clippy::cast_precision_loss)]
    if k.fract() != 0.0 || !(0.0..categories.len() as f64).contains(&k) {
        return Err(format!("unknown: {k} is no position of `categories`"));
    }
    Ok(k)
}

fn source(plan: &mut Plan, i: &InputVar) -> Result<Source, String> {
    match (&i.field, &i.output) {
        (Some(_), Some(_)) => Err("takes `field` or `output`, not both".into()),
        (_, Some(output)) => {
            let o = (plan.outputs.iter().position(|o| &o.name == output))
                .ok_or_else(|| format!("no output variable '{output}'"))?;
            Ok(if plan.outputs[o].method.is_degrees() {
                Source::Degrees(o)
            } else {
                Source::Output(o)
            })
        }
        (field, None) => {
            plan.fields
                .push(field.clone().unwrap_or_else(|| i.name.clone()));
            Ok(Source::Field(plan.fields.len() - 1))
        }
    }
}

pub fn range([lo, hi]: [f64; 2]) -> Result<(f64, f64), String> {
    if lo.is_finite() && hi.is_finite() && lo < hi {
        Ok((lo, hi))
    } else {
        Err(format!("range [{lo}, {hi}] needs finite min < max"))
    }
}

pub fn unique<'n>(
    mut names: impl Iterator<Item = &'n String>,
    name: &str,
    what: &str,
) -> Result<(), String> {
    if name.is_empty() || name == "fired" {
        return Err(format!("{what} name '{name}' is reserved"));
    }
    if name.chars().any(char::is_control) {
        return Err(format!("{what} name {name:?} has a control character"));
    }
    if names.any(|n| n == name) {
        return Err(format!("{what} '{name}' twice"));
    }
    Ok(())
}

/// Marks the terms rules read, and the earlier terms those read.
pub fn mark_used(plan: &mut Plan) {
    let mut used = vec![false; plan.degrees];
    let lits = plan.code.iter().filter_map(|i| match i {
        Instr::Lit(l) => Some(*l),
        _ => None,
    });
    for lit in plan.lits.iter().copied().chain(lits) {
        used[(lit & !NOT) as usize] = true;
    }
    for var in &mut plan.inputs {
        let mine = &mut used[var.offset..var.offset + var.terms.len()];
        for t in (0..mine.len()).rev() {
            if mine[t] {
                for &r in var.shapes[t].reads() {
                    mine[r] = true;
                }
            }
        }
        var.used = (0..mine.len()).filter(|&t| mine[t]).collect();
    }
}
