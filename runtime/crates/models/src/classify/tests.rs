//! Unit tests of `classify`: each match kind, the three precedences,
//! overlap handling, targets and the load errors.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::{Value, json};

use super::Classifiers;
use super::glob::Pattern;
use super::ranges::{self, Overlap, Range, Ranges};

mod chain;
mod defaults;
mod forms;

/// One classifier `c` over `entries` with the switches in `extra`.
#[allow(clippy::needless_pass_by_value)] // `json!` literals read best inline
fn one(extra: Value, entries: Value) -> Result<Classifiers, String> {
    let mut c = json!({"name": "c", "entries": entries});
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    Classifiers::parse(&json!({"classifiers": [c]}))
}

fn run(c: &Classifiers, input: Option<Dynamic>) -> Dynamic {
    c.evaluate(&[input]).remove(0)
}

fn text(c: &Classifiers, input: &str) -> String {
    let v = run(c, Some(input.into()));
    if v.is_unit() {
        "<none>".into()
    } else {
        v.into_string().unwrap()
    }
}

#[test]
fn exact_values_and_case() {
    let c = one(
        json!({"default": "other"}),
        json!([
            {"values": ["5411", "5412"], "to": "food"},
            {"values": ["Fuel"], "to": "fuel", "ignoreCase": true},
            {"values": ["", "-"], "to": "none"}
        ]),
    )
    .unwrap();
    assert_eq!(text(&c, "5412"), "food");
    assert_eq!(text(&c, "FUEL"), "fuel");
    assert_eq!(text(&c, "fuel"), "fuel");
    assert_eq!(text(&c, "5413"), "other");
    assert_eq!(text(&c, ""), "none");
    assert_eq!(run(&c, None).into_string().unwrap(), "none"); // missing reads as ""
    // A number reads as its text: whole numbers without a fraction.
    assert_eq!(
        run(&c, Some(Dynamic::from_float(5411.0)))
            .into_string()
            .unwrap(),
        "food"
    );
    assert_eq!(
        run(&c, Some(Dynamic::from_int(5412)))
            .into_string()
            .unwrap(),
        "food"
    );
}

#[test]
fn empty_values_match_the_missing_value() {
    let c = one(
        json!({}),
        json!([{"to": "unknown"}, {"values": ["a"], "to": "x"}]),
    )
    .unwrap();
    assert_eq!(run(&c, None).into_string().unwrap(), "unknown");
    assert!(run(&c, Some("b".into())).is_unit()); // no default: null
}

#[test]
fn wildcards_star_and_glob() {
    let c = one(
        json!({}),
        json!([
            {"values": ["*telecom*"], "to": "tel", "wildcards": "star", "ignoreCase": true},
            {"values": ["192.168.*"], "to": "private", "wildcards": "star"},
            {"values": ["*.example"], "to": "example", "wildcards": "star"},
            {"values": ["a?c*z"], "to": "glob", "wildcards": "glob"},
            {"values": ["x?y"], "to": "literal", "wildcards": "star"}
        ]),
    )
    .unwrap();
    assert_eq!(text(&c, "My TeleCom AG"), "tel");
    assert_eq!(text(&c, "192.168.1.7"), "private");
    assert_eq!(text(&c, "host.example"), "example");
    assert_eq!(text(&c, "abcz"), "glob");
    assert_eq!(text(&c, "aäc--z"), "glob"); // `?` is one character, not one byte
    assert_eq!(text(&c, "ac-z"), "<none>");
    assert_eq!(text(&c, "x?y"), "literal"); // `?` is no wildcard in `star` mode
    assert_eq!(text(&c, "xay"), "<none>");
}

#[test]
fn patterns_backtrack() {
    let p = Pattern::new("*a*b?c", true);
    assert!(p.matches("xxaxbxbyc"));
    assert!(!p.matches("xxaxbc"));
    assert!(Pattern::new("*", false).matches(""));
    assert!(Pattern::new("a**", false).matches("a"));
    assert!(!Pattern::new("a*b", false).matches("ab-"));
}

#[test]
fn numeric_ranges() {
    let c = one(
        json!({"numericRanges": true, "default": "other"}),
        json!([
            {"values": ["3000-3299"], "to": "airline"},
            {"values": ["0-3", "10"], "to": "low"},
            {"values": ["-5.5--1"], "to": "negative"}
        ]),
    )
    .unwrap();
    assert_eq!(text(&c, "3000"), "airline");
    assert_eq!(text(&c, "3299"), "airline"); // inclusive
    assert_eq!(text(&c, "3299.5"), "other");
    assert_eq!(text(&c, " 2.5 "), "low"); // text is trimmed and parsed
    assert_eq!(text(&c, "10"), "low");
    assert_eq!(text(&c, "-1"), "negative");
    assert_eq!(text(&c, "-0"), "low"); // -0 and 0 are one bound
    assert_eq!(text(&c, "abc"), "other");
    assert_eq!(run(&c, None).into_string().unwrap(), "other"); // missing is no number
    // Without `numericRanges` the same text is an exact value.
    let plain = one(json!({}), json!([{"values": ["0-3"], "to": "t"}])).unwrap();
    assert_eq!(text(&plain, "0-3"), "t");
    assert_eq!(text(&plain, "2"), "<none>");
}

#[test]
fn range_text_parses_strictly() {
    assert_eq!(ranges::parse("3000-3299"), Some((3000.0, 3299.0)));
    assert_eq!(ranges::parse(" -2 - 3.5 "), Some((-2.0, 3.5)));
    assert_eq!(ranges::parse("-5--1"), Some((-5.0, -1.0)));
    for bad in ["3000", "1-", "a-b", "1e3-2e3", "1.-2", "--1-2"] {
        assert_eq!(ranges::parse(bad), None, "{bad}");
    }
}

#[test]
fn precedence_table_exact_first_and_kinds() {
    let entries = json!([
        {"values": ["4*"], "to": "wild", "wildcards": "star"},
        {"values": ["400-499"], "to": "range"},
        {"values": ["450"], "to": "exact"}
    ]);
    let with = |p: &str| {
        one(
            json!({"precedence": p, "numericRanges": true}),
            entries.clone(),
        )
        .unwrap()
    };
    assert_eq!(text(&with("table"), "450"), "wild"); // first in table order
    assert_eq!(text(&with("exactFirst"), "450"), "exact");
    assert_eq!(text(&with("exactFirst"), "451"), "wild"); // then table order
    assert_eq!(text(&with("kinds"), "450"), "exact");
    assert_eq!(text(&with("kinds"), "451"), "range"); // range before wildcard
    assert_eq!(text(&with("kinds"), "4x"), "wild");
}

#[test]
fn overlaps_fail_or_the_first_wins() {
    let entries = json!([
        {"values": ["0-10"], "to": "a"},
        {"values": ["5-20", "x"], "to": "b"},
        {"values": ["x"], "to": "c"}
    ]);
    let ranges_only = json!([entries[0], entries[1]]);
    let err = one(json!({"numericRanges": true}), ranges_only)
        .err()
        .unwrap();
    assert!(
        err.contains("entries 0 and 1: ranges 0-10 and 5-20 overlap"),
        "{err}"
    );
    let first = one(
        json!({"numericRanges": true, "overlap": "firstWins"}),
        entries,
    )
    .unwrap();
    assert_eq!(text(&first, "7"), "a");
    assert_eq!(text(&first, "15"), "b");
    assert_eq!(text(&first, "x"), "b");
    let dup = one(
        json!({}),
        json!([{"values": ["x"], "to": "a"}, {"values": ["x"], "to": "b"}]),
    );
    assert!(dup.err().unwrap().contains("value 'x' has two targets"));
    // The same target twice is no conflict.
    assert!(
        one(
            json!({}),
            json!([{"values": ["x"], "to": "a"}, {"values": ["x"], "to": "a"}])
        )
        .is_ok()
    );
}

#[test]
fn overlapping_pieces_keep_the_earliest_entry() {
    let r = |lo, hi, entry| Range { lo, hi, entry };
    let ranges = Ranges::new(
        vec![
            r(5.0, 8.0, 2),
            r(0.0, 10.0, 1),
            r(3.0, 3.0, 0),
            r(10.0, 12.0, 3),
        ],
        Overlap::FirstWins,
    )
    .unwrap();
    let at = |x: f64| ranges.find(x);
    assert_eq!(at(-1.0), None);
    assert_eq!(at(0.0), Some(1));
    assert_eq!(at(3.0), Some(0));
    assert_eq!(at(3.5), Some(1)); // entry 1 covers [0, 10], before entry 2
    assert_eq!(at(10.0), Some(1));
    assert_eq!(at(11.0), Some(3));
    assert_eq!(at(12.5), None);
    assert_eq!(at(f64::NAN), None);
}

#[test]
fn targets_index_and_number() {
    let cats = json!(["low", "mid", "high"]);
    let index = one(
        json!({"target": "index", "categories": cats, "default": "low"}),
        json!([{"values": ["a"], "to": "high"}, {"values": ["b"], "to": 1}]),
    )
    .unwrap();
    assert_eq!(run(&index, Some("a".into())).as_int().unwrap(), 2);
    assert_eq!(run(&index, Some("b".into())).as_int().unwrap(), 1);
    assert_eq!(run(&index, Some("z".into())).as_int().unwrap(), 0);
    let number = one(
        json!({"target": "number", "default": -1}),
        json!([{"values": ["a"], "to": 2.5}, {"values": ["b"], "to": "7"}]),
    )
    .unwrap();
    assert!((run(&number, Some("a".into())).as_float().unwrap() - 2.5).abs() < f64::EPSILON);
    assert!((run(&number, Some("b".into())).as_float().unwrap() - 7.0).abs() < f64::EPSILON);
    assert!((run(&number, Some("z".into())).as_float().unwrap() + 1.0).abs() < f64::EPSILON);
}

#[test]
fn load_errors_name_the_place() {
    let err = |extra: Value, entries: Value| one(extra, entries).err().unwrap();
    assert!(err(json!({"target": "index"}), json!([])).contains("needs `categories`"));
    let e = err(
        json!({"categories": ["a"]}),
        json!([{"values": ["x"], "to": "b"}]),
    );
    assert!(
        e.contains("classifier 'c': entry 0: 'b' is not one of `categories`"),
        "{e}"
    );
    let e = err(
        json!({"target": "number"}),
        json!([{"values": ["x"], "to": "many"}]),
    );
    assert!(e.contains("'many' is not a number"), "{e}");
    let e = err(
        json!({"numericRanges": true}),
        json!([{"values": ["9-1"], "to": "a"}]),
    );
    assert!(e.contains("range 9-1 is empty"), "{e}");
    let e = err(json!({"colour": 1}), json!([]));
    assert!(e.contains("colour"), "{e}");
    let twice = Classifiers::parse(
        &json!({"classifiers": [{"name": "a", "entries": []}, {"name": "a", "entries": []}]}),
    );
    assert!(twice.err().unwrap().contains("not unique"));
}
