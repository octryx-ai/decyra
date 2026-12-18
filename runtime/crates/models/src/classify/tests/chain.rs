//! A classifier whose `field` names an earlier classifier of the model
//! reads that result; naming a later one is a load error.

use crate::Dynamic;
#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::json;

use super::super::{Classifiers, fields};

#[test]
fn a_classifier_reads_an_earlier_classifiers_result() {
    let model = json!({"classifiers": [
        {"name": "region", "field": "COUNTRY", "entries": [{"values": ["CH", "DE"], "to": "europe"}], "default": "other"},
        {"name": "risk", "field": "region", "entries": [{"values": ["europe"], "to": "low"}], "default": "high"}
    ]});
    let c = Classifiers::parse(&model).unwrap();
    let run = |country: &str| -> Vec<String> {
        (c.evaluate(&[Some(Dynamic::from(country.to_owned())), None])
            .into_iter())
        .map(|v| v.into_string().unwrap())
        .collect()
    };
    assert_eq!(run("CH"), ["europe", "low"]);
    assert_eq!(run("US"), ["other", "high"]);
    // The chained classifier reads no field of `from`, but gives its value.
    let ports = fields(&model).unwrap();
    assert_eq!(
        ports,
        [
            (Some("COUNTRY".to_owned()), "region".to_owned()),
            (None, "risk".to_owned())
        ]
    );
}

#[test]
fn a_field_naming_a_later_classifier_is_refused() {
    let model = json!({"classifiers": [
        {"name": "risk", "field": "region", "entries": [], "default": "high"},
        {"name": "region", "field": "COUNTRY", "entries": [], "default": "other"}
    ]});
    let refused = Classifiers::parse(&model).err().unwrap();
    assert!(
        refused.contains("`field: region` names a later classifier"),
        "{refused}"
    );
}
