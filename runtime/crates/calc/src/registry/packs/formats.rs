//! Registry entries of number texts, JSON and IP numbers: `FORMAT_NUMBER`,
//! `PARSE_JSON`, `TO_JSON`, `IP_NUMBER`.

use serde_json::json;

use super::{Function, Ty, func};

pub(super) fn functions() -> Vec<Function> {
    let mut all = numbers();
    all.extend(json_texts());
    all
}

fn numbers() -> Vec<Function> {
    vec![
        func("FORMAT_NUMBER", "text")
            .param("x", Ty::Any)
            .param("max_decimals", Ty::Number)
            .optional("rounding", Ty::Text, "\"halfUp\"")
            .returns(Ty::Text)
            .blank("A blank value, a list or record, a text that is no number or a value that is not finite gives blank.")
            .describe("The number as plain decimal text: no exponent, the digits of its shortest form, rounded from its exact value to `max_decimals` (0 to 15) decimals where it has more, trailing zeros and the point removed; a value that rounds to zero has no sign. A text is read as a number. `rounding` decides a tie: `halfUp` (away from zero, the default) or `halfEven` (to the even digit, as Java's `DecimalFormat`).")
            .example("FORMAT_NUMBER(1234.5678, 2)", json!("1234.57"))
            .example("FORMAT_NUMBER(2.5, 0)", json!("3"))
            .example("FORMAT_NUMBER(1.1, 3)", json!("1.1"))
            .example("FORMAT_NUMBER(-1.25, 1)", json!("-1.3"))
            .example("FORMAT_NUMBER(-0.0001, 2)", json!("0"))
            .example("FORMAT_NUMBER(\"12.50\", 1)", json!("12.5"))
            .example("FORMAT_NUMBER(12345678.0625, 3, \"halfEven\")", json!("12345678.062"))
            .example("FORMAT_NUMBER(12345678.0625, 3)", json!("12345678.063"))
            .example("FORMAT_NUMBER(10 ^ 20, 3)", json!("100000000000000000000"))
            .example("FORMAT_NUMBER(1.005, 2)", json!("1"))
            .native("formula_format_number"),
        func("IP_NUMBER", "text")
            .param("address", Ty::Text)
            .param("version", Ty::Text)
            .returns(Ty::Text)
            .blank("A blank address, or one that is no address of that version, gives blank.")
            .describe("An IP address as its number, written as decimal text (an IPv6 number does not fit a formula number). `version` `ipv4`: four parts of 1 to 3 digits, each at most 255; `ipv6`: eight groups of 1 to 4 hex digits, `::` once for missing groups, an IPv4 address as the last two.")
            .example("IP_NUMBER(\"1.2.3.4\", \"ipv4\")", json!("16909060"))
            .example("IP_NUMBER(\"::ffff:1.2.3.4\", \"ipv6\")", json!("281470698652420"))
            .example("IP_NUMBER(\"2001:db8::1\", \"ipv6\")", json!("42540766411282592856903984951653826561"))
            .example("IP_NUMBER(\"1.2.3\", \"ipv4\")", json!(null))
            .native("formula_ip_number"),
    ]
}

fn json_texts() -> Vec<Function> {
    vec![
        func("PARSE_JSON", "text")
            .param("text", Ty::Text)
            .optional("fallback", Ty::Any, "()")
            .returns(Ty::Any)
            .blank("A blank or empty text gives blank; a text that is no JSON gives `fallback` (default blank).")
            .describe("The value JSON text stands for: a record, a list, a text, a number, true/false.")
            .example("GET(PARSE_JSON(\"{\"\"a\"\": [1, 2]}\"), \"a\")", json!([1, 2]))
            .example("PARSE_JSON(\"not json\", \"kept\")", json!("kept"))
            .example("PARSE_JSON(\"\")", json!(null))
            .native("formula_parse_json"),
        func("TO_JSON", "text")
            .param("value", Ty::Any)
            .optional("keys", Ty::Any, "()")
            .returns(Ty::Text)
            .blank("A blank value gives `null`; with `keys`, a key the record lacks is left out.")
            .describe("The value as compact JSON text. A record's fields come in its order; with `keys` (a text or a list) only those fields, in the order of the keys.")
            .example("TO_JSON(RECORD(\"b\", 1, \"a\", \"x/y\"))", json!("{\"a\":\"x/y\",\"b\":1}"))
            .example("TO_JSON(RECORD(\"b\", 1, \"a\", 2), LIST(\"b\", \"a\", \"c\"))", json!("{\"b\":1,\"a\":2}"))
            .native("formula_to_json"),
    ]
}
