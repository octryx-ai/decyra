//! `defaults` of the model (settings once for every classifier, a
//! classifier's own one wins) and `values` written as one text (a table
//! cell; empty = no value).

#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::json;

use super::{Classifiers, text};

#[test]
fn defaults_apply_to_every_classifier_unless_it_sets_its_own() {
    let model = json!({
        "defaults": {"numericRanges": true, "default": "other"},
        "classifiers": [
            {"name": "a", "field": "x", "entries": [{"values": ["0-9"], "to": "small"}]},
            {"name": "b", "field": "x", "numericRanges": false, "entries": [{"values": ["0-9"], "to": "text"}]}
        ]
    });
    let c = Classifiers::parse(&model).unwrap();
    let out = c.evaluate(&[Some("5".into()), Some("5".into())]);
    let out: Vec<String> = out.into_iter().map(|v| v.into_string().unwrap()).collect();
    // a: the default range reading; b: its own `numericRanges: false`, so "0-9" is text.
    assert_eq!(out, ["small", "other"]);
    let typo = json!({"defaults": {"numericRange": true}, "classifiers": [
        {"name": "a", "entries": [{"values": ["1"], "to": "x"}]}]});
    assert!(
        Classifiers::parse(&typo).is_err(),
        "a misspelled default fails the load"
    );
}

#[test]
fn values_as_one_text_is_that_value_and_empty_is_none() {
    let model = json!({"classifiers": [{"name": "g", "default": "missing", "entries": [
        {"values": "742", "to": "veterinary"}, {"values": "", "to": "empty"}]}]});
    let c = Classifiers::parse(&model).unwrap();
    assert_eq!(text(&c, "742"), "veterinary");
    assert_eq!(text(&c, ""), "empty");
}
