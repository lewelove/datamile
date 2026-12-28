//! Rules of the shared tree that a Lua value cannot reach directly.
//!
//! A Lua table cannot hold `nil`, so the null rules are proven on the tree
//! instead of through `d.toml.encode`.

use std::collections::BTreeMap;

use super::{Value, from_toml, to_json, to_toml};

/// Empty strings, empty arrays, empty objects, and nulls stay unchanged
/// through the JSON writer.
///
/// This catches a writer that treats empty values as missing.
#[test]
fn to_json_keeps_empty_and_null_values() {
    let tree = object(vec![
        (
            "array",
            Value::Array(vec![
                Value::Null,
                Value::String(String::new()),
                Value::Array(Vec::new()),
                Value::Object(BTreeMap::new()),
            ]),
        ),
        ("null", Value::Null),
    ]);

    assert_eq!(
        to_json(&tree).expect("convert"),
        r#"{"array":[null,"",[],{}],"null":null}"#
    );
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut map = BTreeMap::new();

    for (key, value) in entries {
        map.insert(key.to_string(), value);
    }

    Value::Object(map)
}

/// A `null` object field is dropped, never written as an empty string.
#[test]
fn to_toml_omits_null_fields() {
    let tree = object(vec![("a", Value::Integer(1)), ("b", Value::Null)]);

    assert_eq!(to_toml(&tree).expect("convert"), "a = 1\n");
}

/// A `null` inside an array fails loudly.
#[test]
fn to_toml_rejects_null_array_items() {
    let tree = object(vec![(
        "list",
        Value::Array(vec![Value::Integer(1), Value::Null]),
    )]);

    let err = to_toml(&tree).expect_err("a null in an array must fail");

    assert!(
        format!("{err}").contains("inside a TOML array"),
        "unexpected error: {err}"
    );
}

/// A non-table root fails loudly, because TOML has no root array.
#[test]
fn to_toml_rejects_a_non_table_root() {
    assert!(to_toml(&Value::Array(Vec::new())).is_err());
    assert!(to_toml(&Value::Integer(1)).is_err());
}

/// A TOML `inf` survives the decode as a float, because Lua can hold it.
#[test]
fn from_toml_keeps_a_non_finite_float() {
    let Value::Object(map) = from_toml("a = inf").expect("parse") else {
        panic!("the document must be a table");
    };

    assert_eq!(map.get("a"), Some(&Value::Float(f64::INFINITY)));
}

/// The JSON writer refuses a non-finite float, because JSON has no syntax for
/// one.
#[test]
fn to_json_rejects_a_non_finite_float() {
    let err = to_json(&Value::Float(f64::INFINITY)).expect_err("inf must fail");

    assert!(
        format!("{err}").contains("non-finite"),
        "unexpected error: {err}"
    );
}
