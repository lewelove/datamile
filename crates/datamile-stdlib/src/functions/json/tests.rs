//! `d.json` behaviour: scalars, sorted keys and a lossless round-trip.

use crate::tests::lua;

/// Scalars and sequences encode to their JSON form, and `empty_dict` is the one
/// way to write `{}`.
#[test]
fn encode_writes_scalars_and_sequences() {
    let lua = lua();

    let cases = [
        ("d.json.encode(42)", "42"),
        ("d.json.encode(true)", "true"),
        ("d.json.encode('hi')", "\"hi\""),
        ("d.json.encode({ 1, 2, 3 })", "[1,2,3]"),
        ("d.json.encode({})", "[]"),
        ("d.json.encode(d.tbl.empty_dict())", "{}"),
        ("d.json.encode({ a = { 1, 2 } })", "{\"a\":[1,2]}"),
    ];

    for (expression, expected) in cases {
        let got: String = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("encode");

        assert_eq!(got, expected, "{expression}");
    }
}

/// Object keys are sorted at every depth, so two VMs with different hash order
/// write the same bytes.
#[test]
fn encode_sorts_object_keys() {
    let lua = lua();

    let got: String = lua
        .load("return d.json.encode({ b = 1, a = 2, c = { z = 1, y = 2 } })")
        .eval()
        .expect("encode");

    assert_eq!(got, r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#);
}

/// A non-finite number and a value JSON cannot hold fail loudly.
#[test]
fn encode_rejects_values_json_cannot_hold() {
    let lua = lua();

    for code in [
        "return d.json.encode(0/0)",
        "return d.json.encode(math.huge)",
        "return d.json.encode(function() end)",
        "return d.json.encode({ [{}] = 1 })",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}

/// An empty object decodes with the `empty_dict` marker, so it encodes back as
/// `{}`. An empty array stays an array, so `{}` and `[]` survive a round-trip.
#[test]
fn decode_round_trips_empty_objects_and_arrays() {
    let lua = lua();

    let got: String = lua
        .load("return d.json.encode(d.json.decode('{\"a\":{},\"b\":[]}'))")
        .eval()
        .expect("round trip");

    assert_eq!(got, r#"{"a":{},"b":[]}"#);
}

/// Decoded numbers stay numbers and nested maps stay reachable by key.
#[test]
fn decode_reads_nested_values() {
    let lua = lua();

    let got: String = lua
        .load(
            "local v = d.json.decode('{\"n\":2,\"list\":[1,2]}'); return v.n .. ':' .. v.list[2]",
        )
        .eval()
        .expect("decode");

    assert_eq!(got, "2:2");
}

/// A JSON object null key decodes as an absent key and cannot be written
/// back by encoding the decoded table.
///
/// This catches a decoder that keeps null as a value or an encoder that writes
/// one back from Lua.
#[test]
fn decode_omits_object_null_keys() {
    let lua = lua();

    let got: String = lua
        .load("return d.json.encode(d.json.decode('{\"a\":null,\"b\":1}'))")
        .eval()
        .expect("round trip");

    assert_eq!(got, r#"{"b":1}"#);
}

/// A recursive table fails the encoder instead of recursing until the process
/// runs out of stack.
///
/// This catches a conversion walk without a recursion guard.
#[test]
fn encode_rejects_a_recursive_table() {
    let lua = lua();

    let error = lua
        .load("local t = {}\n t.self = t\n return d.json.encode(t)")
        .eval::<String>()
        .expect_err("a recursive table must fail");

    assert!(
        format!("{error}").contains("recursive table"),
        "unexpected error: {error}"
    );
}

/// Invalid JSON fails loudly instead of returning an empty table.
#[test]
fn decode_rejects_invalid_json() {
    let lua = lua();

    assert!(
        lua.load("return d.json.decode('{')")
            .eval::<mlua::Value>()
            .is_err()
    );
}
