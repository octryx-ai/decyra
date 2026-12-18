//! The type mapping on the bytes a PostgreSQL server sends; the hex strings
//! are what `SELECT …` returned on 19.0.

use serde_json::{Value, json};
use tokio_postgres::types::Type;

use super::decode;

/// The bytes of a hex string.
fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

fn value(ty: &Type, hex: &str) -> Result<Value, String> {
    decode(ty, Some(&bytes(hex)))
}

#[test]
fn integers_and_booleans_are_numbers_and_booleans() {
    assert_eq!(value(&Type::INT2, "0001"), Ok(json!(1)));
    assert_eq!(value(&Type::INT2, "8000"), Ok(json!(i16::MIN)));
    assert_eq!(value(&Type::INT4, "ffffffff"), Ok(json!(-1)));
    assert_eq!(value(&Type::INT8, "0000000000000003"), Ok(json!(3)));
    assert_eq!(value(&Type::INT8, "8000000000000000"), Ok(json!(i64::MIN)));
    assert_eq!(value(&Type::BOOL, "01"), Ok(json!(true)));
    assert_eq!(value(&Type::BOOL, "00"), Ok(json!(false)));
}

#[test]
fn floats_are_numbers_unless_they_are_not_finite() {
    assert_eq!(value(&Type::FLOAT4, "3fc00000"), Ok(json!(1.5)));
    assert_eq!(
        value(&Type::FLOAT4, "3dcccccd"),
        Ok(json!(f64::from(0.1f32)))
    );
    assert_eq!(value(&Type::FLOAT8, "4004000000000000"), Ok(json!(2.5)));
    let nan = value(&Type::FLOAT8, "7ff8000000000000").unwrap_err();
    assert!(nan.contains("float8") && nan.contains("NaN"), "{nan}");
    assert!(value(&Type::FLOAT8, "7ff0000000000000").is_err());
    assert!(value(&Type::FLOAT8, "fff0000000000000").is_err());
}

#[test]
fn numeric_is_the_text_the_server_writes() {
    for (hex, text) in [
        ("0002000000000002000108fc", "1.23"),
        ("0001ffff0000000103e8", "0.1"),
        (
            "000700040000000504d2162e23340d801ed204d21388",
            "12345678901234567890.12345",
        ),
        ("00000000c0000000", "NaN"),
        ("00000000d0000020", "Infinity"),
        ("00000000f0000020", "-Infinity"),
        ("0001ffff400000011388", "-0.5"),
        ("00010001000000000001", "10000"),
        ("0001fffe000000060064", "0.000001"),
        ("0000000000000000", "0"),
        ("00010000000000010001", "1.0"),
        ("0000000000000004", "0.0000"),
        ("00010000400000000001", "-1"),
    ] {
        assert_eq!(value(&Type::NUMERIC, hex), Ok(json!(text)), "{hex}");
    }
}

#[test]
fn numeric_groups_that_are_missing_count_as_zero() {
    // Hand-built: fewer digits than the weight or the scale needs, and a
    // leading zero group a stored value does not have.
    assert_eq!(
        value(&Type::NUMERIC, "00010002000000000005"),
        Ok(json!("500000000"))
    );
    assert_eq!(
        value(&Type::NUMERIC, "00010000000000060001"),
        Ok(json!("1.000000"))
    );
    assert_eq!(
        value(&Type::NUMERIC, "0002000140000003000c0d48"),
        Ok(json!("-123400.000"))
    );
    assert_eq!(
        value(&Type::NUMERIC, "000200010000000000000005"),
        Ok(json!("5"))
    );
}

#[test]
fn text_types_are_text() {
    assert_eq!(value(&Type::TEXT, "78"), Ok(json!("x")));
    assert_eq!(value(&Type::VARCHAR, "79"), Ok(json!("y")));
    assert_eq!(value(&Type::BPCHAR, "7a2020"), Ok(json!("z  ")));
    assert_eq!(value(&Type::NAME, "6e"), Ok(json!("n")));
    assert_eq!(value(&Type::CHAR, "75"), Ok(json!("u")));
    assert_eq!(value(&Type::TEXT, "c3a4"), Ok(json!("ä")));
    assert!(value(&Type::TEXT, "ff").is_err());
}

#[test]
fn timestamps_are_rfc_3339_in_utc() {
    assert_eq!(
        value(&Type::TIMESTAMPTZ, "000304f16bc96a40"),
        Ok(json!("2026-12-06T08:11:12.123456Z"))
    );
    assert_eq!(
        value(&Type::TIMESTAMP, "000304f318eed000"),
        Ok(json!("2026-12-06T10:11:12Z"))
    );
    assert_eq!(
        value(&Type::TIMESTAMP, "ff1fe2ffc59c6000"),
        Ok(json!("0001-01-01T00:00:00Z"))
    );
    let infinity = value(&Type::TIMESTAMPTZ, "7fffffffffffffff").unwrap_err();
    assert!(infinity.contains("infinity"), "{infinity}");
    assert!(value(&Type::TIMESTAMP, "8000000000000000").is_err());
}

#[test]
fn json_and_jsonb_are_json() {
    assert_eq!(value(&Type::JSON, "7b2261223a20317d"), Ok(json!({"a": 1})));
    let both = "017b2261223a20312c202262223a205b312c20325d7d";
    assert_eq!(value(&Type::JSONB, both), Ok(json!({"a": 1, "b": [1, 2]})));
    assert_eq!(value(&Type::JSONB, "016e756c6c"), Ok(Value::Null));
    assert!(value(&Type::JSONB, "027b7d").is_err());
    assert!(value(&Type::JSON, "7b").is_err());
}

#[test]
fn sql_null_is_null_for_every_type() {
    for ty in [
        Type::INT8,
        Type::TEXT,
        Type::NUMERIC,
        Type::TIMESTAMPTZ,
        Type::JSONB,
        Type::BOOL,
    ] {
        assert_eq!(decode(&ty, None), Ok(Value::Null));
    }
}

#[test]
fn a_type_the_block_does_not_map_fails() {
    let error = value(&Type::DATE, "0000266c").unwrap_err();
    assert!(error.contains("type date is not mapped"), "{error}");
    assert!(value(&Type::UUID, "a0eebc999c0b4ef8bb6d6bb9bd380a11").is_err());
}

#[test]
fn a_value_of_the_wrong_length_fails() {
    assert!(value(&Type::INT4, "0001").is_err());
    assert!(value(&Type::INT8, "").is_err());
    assert!(value(&Type::NUMERIC, "0002000000000002000108").is_err());
    assert!(value(&Type::NUMERIC, "0002000000000002000108fcff").is_err());
}
