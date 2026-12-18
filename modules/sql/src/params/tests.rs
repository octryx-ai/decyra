//! The scan of a query: what becomes a parameter and what stays text, and
//! how a value is written into the bind message.

use bytes::BytesMut;
use serde_json::{Value, json};
use tokio_postgres::types::{Format, IsNull, ToSql, Type};

use super::{Param, bind};

fn bound(sql: &str) -> (String, Vec<String>) {
    let bound = bind(sql).unwrap();
    (bound.sql, bound.names)
}

#[test]
fn named_parameters_become_numbers_in_order() {
    let (sql, names) = bound("SELECT * FROM t WHERE a = $account AND b >= $since");
    assert_eq!(sql, "SELECT * FROM t WHERE a = $1 AND b >= $2");
    assert_eq!(names, ["account", "since"]);
}

#[test]
fn a_name_used_twice_has_one_number() {
    let (sql, names) = bound("SELECT $a, $b, $a, $b, $a");
    assert_eq!(sql, "SELECT $1, $2, $1, $2, $1");
    assert_eq!(names, ["a", "b"]);
}

#[test]
fn a_name_may_hold_digits_and_underscores() {
    let (sql, names) = bound("SELECT $account_id, $_min2, $x9");
    assert_eq!(sql, "SELECT $1, $2, $3");
    assert_eq!(names, ["account_id", "_min2", "x9"]);
}

#[test]
fn text_in_strings_and_identifiers_stays() {
    let sql =
        "SELECT '$account', \"$min\", 'it''s $x', E'a\\'$y', U&'\\$z', $$ $w $$, $tag$ $v $tag$";
    assert_eq!(bound(sql), (sql.to_owned(), Vec::new()));
}

#[test]
fn comments_are_skipped() {
    let (sql, names) = bound("-- $a\n/* $b /* $c */ $d */ SELECT $e -- $f");
    assert_eq!(sql, "-- $a\n/* $b /* $c */ $d */ SELECT $1 -- $f");
    assert_eq!(names, ["e"]);
}

#[test]
fn a_dollar_inside_an_identifier_stays() {
    let sql = "SELECT a$b, x$$y, foo$bar$baz FROM t";
    assert_eq!(bound(sql), (sql.to_owned(), Vec::new()));
}

#[test]
fn a_parameter_may_follow_a_quote_or_a_bracket() {
    let (sql, names) = bound("WHERE (a)=$x AND \"b\"=$y AND 'c'=$z AND 1+1=$w");
    assert_eq!(sql, "WHERE (a)=$1 AND \"b\"=$2 AND 'c'=$3 AND 1+1=$4");
    assert_eq!(names, ["x", "y", "z", "w"]);
}

#[test]
fn a_dollar_quoted_string_ends_at_its_tag() {
    let (sql, names) = bound("$a$ $b $a$ $c");
    assert_eq!(sql, "$a$ $b $a$ $1");
    assert_eq!(names, ["c"]);
}

#[test]
fn an_unterminated_quote_keeps_the_rest_as_text() {
    let sql = "SELECT 'abc $x";
    assert_eq!(bound(sql), (sql.to_owned(), Vec::new()));
}

#[test]
fn text_outside_ascii_is_kept() {
    let sql = "SELECT 'héllo $x', \"größe $y\", $café, 'ünterminiert $z";
    assert_eq!(bound(sql), (sql.to_owned(), Vec::new()));
}

#[test]
fn a_lone_dollar_stays() {
    let sql = "SELECT a $ b, $";
    assert_eq!(bound(sql), (sql.to_owned(), Vec::new()));
}

#[test]
fn positional_parameters_are_refused() {
    let error = bind("SELECT * FROM t WHERE a = $1 AND b = $2").unwrap_err();
    assert!(error.contains("positional parameters"), "{error}");
    // Inside text it is not one.
    assert_eq!(bound("SELECT '$1'").1, Vec::<String>::new());
}

fn written(value: &Value) -> Result<Option<String>, String> {
    let mut out = BytesMut::new();
    match Param(value).to_sql_checked(&Type::UNKNOWN, &mut out) {
        Ok(IsNull::Yes) => Ok(None),
        Ok(IsNull::No) => Ok(Some(String::from_utf8(out.to_vec()).unwrap())),
        Err(error) => Err(error.to_string()),
    }
}

#[test]
fn a_value_is_written_as_the_text_the_server_parses() {
    assert_eq!(
        written(&json!("x' OR '1'='1")),
        Ok(Some("x' OR '1'='1".to_owned()))
    );
    assert_eq!(written(&json!("")), Ok(Some(String::new())));
    assert_eq!(written(&json!(42)), Ok(Some("42".to_owned())));
    assert_eq!(written(&json!(-1.5)), Ok(Some("-1.5".to_owned())));
    assert_eq!(written(&json!(true)), Ok(Some("true".to_owned())));
    assert_eq!(written(&json!(false)), Ok(Some("false".to_owned())));
    assert_eq!(written(&Value::Null), Ok(None));
}

#[test]
fn a_list_or_record_is_its_json_text() {
    assert_eq!(written(&json!([1, "a"])), Ok(Some("[1,\"a\"]".to_owned())));
    assert_eq!(written(&json!({"a": 1})), Ok(Some("{\"a\":1}".to_owned())));
}

#[test]
fn a_parameter_goes_out_in_the_text_format() {
    let format = Param(&json!("x")).encode_format(&Type::INT8);
    assert!(matches!(format, Format::Text));
}
