use std::collections::BTreeMap;
use std::fmt::Write as _;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use decyra_sdk::signed::verify_lines;
use serde_json::json;

#[test]
fn only_the_pinned_key_and_exact_document_are_accepted() {
    let seed = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(seed.as_ref()).unwrap();
    let mut public = String::new();
    for byte in key.public_key().as_ref() {
        write!(public, "{byte:02x}").unwrap();
    }
    let pinned = BTreeMap::from([("test".to_owned(), public)]);
    let signed = key.sign(b"items\ntest\n1\napple\npear");
    let signature = json!({
        "alg": "Ed25519", "keyId": "test", "value": STANDARD.encode(signed.as_ref())
    });
    let check = |domain: &str, generation: &str, item: &str, trusted: &BTreeMap<String, String>| {
        let lines = vec![item.to_owned(), "apple".to_owned()];
        verify_lines(Some(&signature), domain, generation, lines, trusted)
    };
    assert_eq!(check("items", "1", "pear", &pinned), Ok(()));
    assert!(check("items", "1", "pear", &BTreeMap::new()).is_err());
    assert!(check("items", "2", "pear", &pinned).is_err());
    assert!(check("items", "1", "plum", &pinned).is_err());
    assert!(check("prices", "1", "pear", &pinned).is_err());
}
