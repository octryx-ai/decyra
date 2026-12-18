//! Case folding as Python's `str.lower()`, the text of numbers
//! (`numberText`) and inputs that are no number against ranges
//! (`nonNumber`).

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::json;

use super::{one, run, text};

#[test]
fn final_sigma_lowercases_as_python() {
    // Python: "ΟΔΟΣ".lower() == "οδος" with a final sigma "ς".
    let c = one(
        json!({"default": "no"}),
        json!([{"values": ["οδος"], "to": "yes", "ignoreCase": true}]),
    )
    .unwrap();
    assert_eq!(text(&c, "ΟΔΟΣ"), "yes");
    assert_eq!(text(&c, "ΟΔΟσ"), "no"); // a written medial sigma stays medial: "οδοσ"
}

#[test]
fn number_text_python() {
    let entries =
        json!([{"values": ["1e-05", "1e+16"], "to": "py"}, {"values": ["0.00001"], "to": "rs"}]);
    let input = |x: f64| Some(Dynamic::from_float(x));
    let rust = one(json!({}), entries.clone()).unwrap();
    assert_eq!(run(&rust, input(1e-5)).into_string().unwrap(), "rs");
    assert!(run(&rust, input(1e16)).is_unit()); // "10000000000000000"
    let python = one(json!({"numberText": "python"}), entries).unwrap();
    assert_eq!(run(&python, input(1e-5)).into_string().unwrap(), "py");
    assert_eq!(run(&python, input(1e16)).into_string().unwrap(), "py");
}

#[test]
fn non_number_zero_matches_a_range_with_zero() {
    let entries = json!([{"values": ["0-3"], "to": "low"}]);
    let nan = one(
        json!({"numericRanges": true, "default": "none"}),
        entries.clone(),
    )
    .unwrap();
    assert_eq!(text(&nan, "abc"), "none");
    assert_eq!(run(&nan, None).into_string().unwrap(), "none");
    let zero = one(
        json!({"numericRanges": true, "default": "none", "nonNumber": "zero"}),
        entries,
    )
    .unwrap();
    assert_eq!(text(&zero, "abc"), "low");
    assert_eq!(run(&zero, None).into_string().unwrap(), "low");
    assert_eq!(text(&zero, "7"), "none");
}
