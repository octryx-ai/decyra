//! Unit tests of the fuzzy block against hand-computed values; each
//! expected number comes with its formula.

mod consequents;
mod data;
mod degrees;
mod kinds;
mod model;
mod props;
mod view;

use serde_json::json;

use super::config::{And, Or};
use super::eval::{and, or};
use super::shape::Shape;

fn shape(term: serde_json::Value) -> Shape {
    let mut term = term;
    term["name"] = json!("t");
    let term = serde_json::from_value(term).unwrap();
    super::term::shapes(&[term], None).unwrap().1.remove(0)
}

fn close(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
}

#[test]
fn triangle_and_trapezoid() {
    let t = shape(json!({"triangle": [0.0, 5.0, 10.0]}));
    close(t.degree(2.5, &[]), 0.5); // (2.5 - 0) / (5 - 0)
    close(t.degree(7.5, &[]), 0.5); // (10 - 7.5) / (10 - 5)
    close(t.degree(5.0, &[]), 1.0);
    close(t.degree(-1.0, &[]), 0.0);
    close(t.degree(10.0, &[]), 0.0);
    let edge = shape(json!({"triangle": [0.0, 0.0, 10.0]}));
    close(edge.degree(0.0, &[]), 1.0); // vertical left edge: the peak counts
    close(edge.degree(4.0, &[]), 0.6); // (10 - 4) / 10
    let z = shape(json!({"trapezoid": [0.0, 2.0, 4.0, 8.0]}));
    close(z.degree(1.0, &[]), 0.5); // (1 - 0) / (2 - 0)
    close(z.degree(3.0, &[]), 1.0);
    close(z.degree(6.0, &[]), 0.5); // (8 - 6) / (8 - 4)
    close(z.peak(0.0, 10.0), 3.0); // middle of the core [2, 4]
}

#[test]
fn singleton_shoulders_gaussian_points() {
    let single = shape(json!({"singleton": 3.0}));
    close(single.degree(3.0, &[]), 1.0);
    close(single.degree(3.000_001, &[]), 0.0);
    let left = shape(json!({"shoulderLeft": [2.0, 4.0]}));
    close(left.degree(1.0, &[]), 1.0);
    close(left.degree(3.0, &[]), 0.5); // (4 - 3) / (4 - 2)
    close(left.degree(5.0, &[]), 0.0);
    close(left.peak(0.0, 10.0), 1.0); // middle of the core [0, 2]
    let right = shape(json!({"shoulderRight": [2.0, 4.0]}));
    close(right.degree(3.0, &[]), 0.5); // (3 - 2) / (4 - 2)
    close(right.degree(9.0, &[]), 1.0);
    close(right.peak(0.0, 10.0), 7.0); // middle of the core [4, 10]
    let gauss = shape(json!({"gaussian": [0.0, 1.0]}));
    close(gauss.degree(1.0, &[]), (-0.5_f64).exp()); // exp(-(1-0)^2 / (2 * 1^2))
    close(gauss.degree(0.0, &[]), 1.0);
    let line = shape(json!({"points": [[0.0, 0.0], [2.0, 1.0], [4.0, 0.5]]}));
    close(line.degree(1.0, &[]), 0.5); // 0 + (1 - 0) * (1 - 0) / (2 - 0)
    close(line.degree(3.0, &[]), 0.75); // 1 + (0.5 - 1) * (3 - 2) / (4 - 2)
    close(line.degree(5.0, &[]), 0.5); // flat beyond the last point
    close(line.degree(-1.0, &[]), 0.0);
    close(line.peak(0.0, 10.0), 2.0);
}

#[test]
fn shapes_with_wrong_parameters_fail() {
    for (term, why) in [
        (json!({"name": "t"}), "needs one"),
        (
            json!({"name": "t", "singleton": 1.0, "gaussian": [0.0, 1.0]}),
            "more than one",
        ),
        (
            json!({"name": "t", "triangle": [5.0, 1.0, 9.0]}),
            "invalid parameters",
        ),
        (
            json!({"name": "t", "trapezoid": [0.0, 0.0, 0.0, 0.0]}),
            "invalid parameters",
        ),
        (
            json!({"name": "t", "gaussian": [0.0, 0.0]}),
            "invalid parameters",
        ),
        (
            json!({"name": "t", "points": [[0.0, 0.0], [0.0, 1.0], [0.0, 0.5]]}),
            "invalid parameters",
        ),
        (
            json!({"name": "t", "points": [[0.0, 0.0], [1.0, 2.0]]}),
            "invalid parameters",
        ),
    ] {
        let term = serde_json::from_value(term).unwrap();
        let error = super::term::shapes(&[term], None).unwrap_err();
        assert!(error.contains(why), "{error}");
    }
}

#[test]
fn operator_sets() {
    close(and(And::Min, 0.3, 0.6), 0.3);
    close(and(And::Product, 0.3, 0.6), 0.18); // 0.3 * 0.6
    close(and(And::Bounded, 0.3, 0.6), 0.0); // max(0, 0.3 + 0.6 - 1)
    close(and(And::Bounded, 0.7, 0.6), 0.3); // max(0, 0.7 + 0.6 - 1)
    close(or(Or::Max, 0.3, 0.6), 0.6);
    close(or(Or::ProbabilisticSum, 0.3, 0.6), 0.72); // 0.3 + 0.6 - 0.3 * 0.6
    close(or(Or::Bounded, 0.3, 0.6), 0.9); // min(1, 0.3 + 0.6)
    close(or(Or::Bounded, 0.7, 0.6), 1.0);
}

#[test]
fn rules_parse_with_precedence_and_weights() {
    use super::rule::{Cond, parse};
    let r = parse("if a is x or b is not y and (c is z) then o is t and p is u with 0.5").unwrap();
    let is = |v: &str, t: &str, not| {
        Box::new(Cond::Is {
            var: v.into(),
            term: t.into(),
            not,
        })
    };
    let and = Cond::And(is("b", "y", true), is("c", "z", false));
    assert_eq!(r.cond, Cond::Or(is("a", "x", false), Box::new(and)));
    // One `WITH` after the last of several consequents weighs them all.
    let then = |v: &str, t: &str, w| (v.to_owned(), t.to_owned(), w);
    assert_eq!(
        r.then,
        [then("o", "t", Some(0.5)), then("p", "u", Some(0.5))]
    );
    let each = parse("IF a IS x THEN o IS t WITH 40 AND p IS u AND q IS v WITH 80").unwrap();
    assert_eq!(
        each.then,
        [
            then("o", "t", Some(40.0)),
            then("p", "u", None),
            then("q", "v", Some(80.0))
        ]
    );
    for (text, why) in [
        ("a is x then o is t", "expected IF"),
        ("IF a is x", "expected THEN"),
        ("IF a is x THEN o is t WITH -2", "weight '-2'"),
        ("IF (a is x THEN o is t", "expected ')'"),
        ("IF a is x THEN o is t extra", "unexpected 'extra'"),
        ("IF a is x; THEN o is t", "unexpected character"),
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains(why), "{text}: {error}");
    }
}

#[test]
fn quoted_names_in_rules() {
    use super::rule::{Cond, parse};
    let is = |v: &str, t: &str| {
        Box::new(Cond::Is {
            var: v.into(),
            term: t.into(),
            not: false,
        })
    };
    let then = |v: &str, t: &str| (v.to_owned(), t.to_owned(), None);
    let quoted = parse(r#"IF "a b" IS "¬high" AND c IS "AND" THEN "o\"x" IS "t.1""#).unwrap();
    let and = Cond::And(is("a b", "¬high"), is("c", "AND"));
    assert_eq!(quoted.cond, and);
    assert_eq!(quoted.then, [then("o\"x", "t.1")]);
    for (text, why) in [
        ("IF a is \"x THEN o is t", "not closed"),
        ("IF a is \"\" THEN o is t", "is empty"),
        ("IF a is \"x\\n\" THEN o is t", "only"),
        ("IF a is \"x\ty\" THEN o is t", "control character"),
    ] {
        let error = parse(text).unwrap_err();
        assert!(error.contains(why), "{text}: {error}");
    }
}
