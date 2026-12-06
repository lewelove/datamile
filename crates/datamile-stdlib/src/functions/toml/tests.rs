//! `d.toml` behaviour: sorted keys, sections, arrays and strict roots.

use crate::tests::lua;

/// A map encodes to TOML with sorted keys.
#[test]
fn encode_writes_sorted_keys() {
    let lua = lua();

    let got: String = lua
        .load("return d.toml.encode({ b = 1, a = 'x' })")
        .eval()
        .expect("encode");

    assert_eq!(got, "a = \"x\"\nb = 1\n");
}

/// A nested map becomes a section and a list becomes an array.
#[test]
fn encode_writes_sections_and_arrays() {
    let lua = lua();

    let got: String = lua
        .load("return d.toml.encode({ album = { title = 'x' }, list = { 1, 2 } })")
        .eval()
        .expect("encode");

    assert_eq!(
        got,
        "list = [\n    1,\n    2,\n]\n\n[album]\ntitle = \"x\"\n"
    );
}

/// A top-level list, scalar or `nil` fails loudly, because TOML has no root
/// array. A plain `{}` is an empty list, so it fails too; only
/// `d.tbl.empty_dict()` gives an empty table.
#[test]
fn encode_rejects_a_list_or_scalar_root() {
    let lua = lua();

    for code in [
        "return d.toml.encode(42)",
        "return d.toml.encode('text')",
        "return d.toml.encode(nil)",
        "return d.toml.encode({ 1, 2 })",
        "return d.toml.encode({})",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}

/// `d.tbl.empty_dict()` encodes as a table, so it survives a round-trip as a
/// map and not as a list.
#[test]
fn encode_keeps_an_empty_dict_a_table() {
    let lua = lua();

    let still_a_map: bool = lua
        .load(
            "local back = d.toml.decode(d.toml.encode(d.tbl.empty_dict())); return d.tbl.islist(back) == false",
        )
        .eval()
        .expect("round trip");

    assert!(still_a_map);
}

/// Decoded values keep their types, and a TOML datetime becomes a string.
#[test]
fn decode_reads_values_and_datetimes() {
    let lua = lua();

    let got: String = lua
        .load(
            r"
            local v = d.toml.decode('year = 2024\nwhen = 2024-01-02T03:04:05Z')
            return v.year .. ':' .. v.when
            ",
        )
        .eval()
        .expect("decode");

    assert_eq!(got, "2024:2024-01-02T03:04:05Z");
}

/// A round-trip keeps nested values.
#[test]
fn decode_round_trips_a_nested_map() {
    let lua = lua();

    let got: String = lua
        .load(
            "local v = d.toml.decode(d.toml.encode({ nested = { title = 'x' } })); return v.nested.title",
        )
        .eval()
        .expect("round trip");

    assert_eq!(got, "x");
}

/// TOML allows non-finite floats, so they survive both directions.
#[test]
fn non_finite_floats_survive_a_round_trip() {
    let lua = lua();

    let encoded: String = lua
        .load("return d.toml.encode({ inf = math.huge, nan = 0/0 })")
        .eval()
        .expect("encode");
    assert_eq!(encoded, "inf = inf\nnan = nan\n");

    let decoded: bool = lua
        .load(
            r"
            local v = d.toml.decode('inf = inf\nnan = nan')
            return v.inf == math.huge and v.nan ~= v.nan
            ",
        )
        .eval()
        .expect("decode");
    assert!(decoded);
}

/// Invalid TOML fails loudly.
#[test]
fn decode_rejects_invalid_toml() {
    let lua = lua();

    assert!(
        lua.load("return d.toml.decode('[album')")
            .eval::<mlua::Value>()
            .is_err()
    );
}
