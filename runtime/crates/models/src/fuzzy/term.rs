//! Terms as declared to shapes: exactly one membership function each,
//! parameters checked, references to earlier terms and categories resolved.

use std::collections::HashSet;

use serde_json::Value;

use super::config::{Continuity, Term};
use super::shape::{Cmp, Shape};

/// The names and shapes of a variable's terms; names unique, a term reads
/// only earlier terms.
pub fn shapes(
    terms: &[Term],
    categories: Option<&[String]>,
) -> Result<(Vec<String>, Vec<Shape>), String> {
    let names = names(terms)?;
    let mut shapes = Vec::with_capacity(terms.len());
    for (i, t) in terms.iter().enumerate() {
        let shape =
            shape(t, &names[..i], categories).map_err(|e| format!("term '{}': {e}", t.name))?;
        shapes.push(shape);
    }
    Ok((names, shapes))
}

/// The terms of an input with `categories`: each category a term of its
/// name (1 for that category, else 0) unless a declared term has the name,
/// these first, so a declared term may read them (`not`, `anyOf`, `allOf`).
pub fn with_categories(declared: &[Term], categories: Option<&[String]>) -> Vec<Term> {
    let own = |c: &String| declared.iter().any(|t| &t.name == c);
    let implicit = (categories.into_iter().flatten())
        .filter(|c| !own(c))
        .map(|c| Term {
            one_of: Some(vec![Value::String(c.clone())]),
            ..Term::named(c.clone())
        });
    implicit.chain(declared.iter().cloned()).collect()
}

/// The names of terms, unique and at least one.
pub fn names(terms: &[Term]) -> Result<Vec<String>, String> {
    if terms.is_empty() {
        return Err("needs terms".into());
    }
    let mut seen = HashSet::new();
    for t in terms {
        if t.name.is_empty() || t.name.chars().any(char::is_control) {
            return Err(format!(
                "term name {:?}: empty or with a control character",
                t.name
            ));
        }
        if !seen.insert(t.name.as_str()) {
            return Err(format!("term '{}' twice", t.name));
        }
    }
    Ok(terms.iter().map(|t| t.name.clone()).collect())
}

fn shape(t: &Term, earlier: &[String], categories: Option<&[String]>) -> Result<Shape, String> {
    let find = |name: &String| {
        (earlier.iter().position(|e| e == name))
            .ok_or_else(|| format!("'{name}' is not an earlier term"))
    };
    let list = |names: &Vec<String>| -> Result<Vec<usize>, String> {
        if names.is_empty() {
            return Err("needs terms to combine".into());
        }
        names.iter().map(find).collect()
    };
    if t.ramp.is_some_and(|[a, b]| a.total_cmp(&b).is_eq()) {
        return Err("ramp needs two different values".into());
    }
    let mut given: Vec<Result<Shape, String>> = plain(t).into_iter().map(Ok).collect();
    given.extend(t.one_of.as_ref().map(|c| one_of(c, categories)));
    given.extend(t.not.as_ref().map(|n| find(n).map(Shape::Not)));
    given.extend(t.any_of.as_ref().map(|n| list(n).map(Shape::AnyOf)));
    given.extend(t.all_of.as_ref().map(|n| list(n).map(Shape::AllOf)));
    if given.len() > 1 {
        return Err("has more than one membership function".into());
    }
    let shape = given.pop().ok_or("needs one membership function")??;
    if t.continuity.is_some() && !matches!(shape, Shape::Points { .. }) {
        return Err("`continuity` needs `points`".into());
    }
    checked(shape)
}

/// `ramp: [a, b]`: the points `(a, 0), (b, 1)` in rising order.
fn ramp(a: f64, b: f64, left: bool) -> Shape {
    let points = if a < b {
        vec![(a, 0.0), (b, 1.0)]
    } else {
        vec![(b, 1.0), (a, 0.0)]
    };
    Shape::Points { points, left }
}

/// The membership functions given by parameters alone.
fn plain(t: &Term) -> Vec<Shape> {
    let left = t.continuity == Some(Continuity::Left);
    let points = |p: &Vec<[f64; 2]>| Shape::Points {
        points: p.iter().map(|&[x, y]| (x, y)).collect(),
        left,
    };
    [
        t.triangle.map(|[a, b, c]| Shape::Triangle(a, b, c)),
        t.trapezoid.map(|[a, b, c, d]| Shape::Trapezoid(a, b, c, d)),
        t.singleton.map(Shape::Singleton),
        t.shoulder_left.map(|[a, b]| Shape::ShoulderLeft(a, b)),
        t.shoulder_right.map(|[a, b]| Shape::ShoulderRight(a, b)),
        t.ramp.map(|[a, b]| ramp(a, b, left)),
        t.gaussian.map(|[m, s]| Shape::Gaussian(m, s)),
        t.points.as_ref().map(points),
        t.eq.map(|v| Shape::Compare(Cmp::Eq, v)),
        t.ge.map(|v| Shape::Compare(Cmp::Ge, v)),
        t.gt.map(|v| Shape::Compare(Cmp::Gt, v)),
        t.le.map(|v| Shape::Compare(Cmp::Le, v)),
        t.lt.map(|v| Shape::Compare(Cmp::Lt, v)),
        t.direct.filter(|d| *d).map(|_| Shape::Direct),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Categories by name (with `categories`) or index.
/// A category as its index: a name of `categories` or a number.
pub fn category(v: &Value, categories: Option<&[String]>) -> Result<f64, String> {
    match (v, categories) {
        (Value::String(name), Some(names)) => (names.iter().position(|n| n == name))
            .map(|i| f64::from(u32::try_from(i).unwrap_or(u32::MAX)))
            .ok_or_else(|| format!("'{name}' is not a category")),
        (Value::Number(n), _) => n.as_f64().ok_or_else(|| format!("'{n}' is not a number")),
        (other, _) => Err(format!("'{other}' is not a category")),
    }
}

fn one_of(set: &[Value], categories: Option<&[String]>) -> Result<Shape, String> {
    let index = |v: &Value| category(v, categories);
    if set.is_empty() {
        return Err("`oneOf` needs categories".into());
    }
    Ok(Shape::OneOf(
        set.iter().map(index).collect::<Result<_, _>>()?,
    ))
}

fn checked(shape: Shape) -> Result<Shape, String> {
    let ordered = |p: &[f64]| p.iter().all(|x| x.is_finite()) && p.is_sorted();
    let ok = match &shape {
        Shape::Triangle(a, b, c) => ordered(&[*a, *b, *c]) && a < c,
        Shape::Trapezoid(a, b, c, d) => ordered(&[*a, *b, *c, *d]) && a < d,
        Shape::Singleton(x) | Shape::Compare(_, x) => x.is_finite(),
        Shape::ShoulderLeft(a, b) | Shape::ShoulderRight(a, b) => ordered(&[*a, *b]),
        Shape::Gaussian(m, s) => m.is_finite() && s.is_finite() && *s > 0.0,
        Shape::Points { points: p, .. } => {
            p.len() >= 2
                && p.iter()
                    .all(|(x, y)| x.is_finite() && (0.0..=1.0).contains(y))
                && p.windows(2).all(|w| w[0].0 <= w[1].0)
                && p.windows(3).all(|w| w[0].0 < w[2].0)
        }
        Shape::OneOf(set) => set.iter().all(|x| x.is_finite()),
        Shape::Not(_) | Shape::AnyOf(_) | Shape::AllOf(_) | Shape::Direct => true,
    };
    if ok {
        Ok(shape)
    } else {
        Err(format!("invalid parameters {shape:?}"))
    }
}

/// True when a term declares no membership function.
pub fn is_bare(t: &Term) -> bool {
    let sets = [
        t.triangle.is_none(),
        t.trapezoid.is_none(),
        t.singleton.is_none(),
    ];
    let shoulders = [
        t.shoulder_left.is_none(),
        t.shoulder_right.is_none(),
        t.gaussian.is_none(),
        t.ramp.is_none(),
    ];
    let compares = [t.eq, t.ge, t.gt, t.le, t.lt].iter().all(Option::is_none);
    let others = t.points.is_none()
        && t.continuity.is_none()
        && t.one_of.is_none()
        && t.not.is_none()
        && t.any_of.is_none()
        && t.all_of.is_none()
        && t.direct.is_none();
    sets.iter().chain(&shoulders).all(|b| *b) && compares && others
}
