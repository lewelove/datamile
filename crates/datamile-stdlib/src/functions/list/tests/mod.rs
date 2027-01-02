//! `d.list` behaviour: data-first helpers over 1-based sequences.

use mlua::Table;

use crate::tests::lua;

/// `extend` appends the whole source list, or the requested slice, into `dst`.
#[test]
fn extend_appends_and_mutates_the_target() {
    let lua = lua();

    let all: Table = lua
        .load("local dst = { 1 }; local same = d.list.extend(dst, { 2, 3 }); return { same = same == dst, dst = dst }")
        .eval()
        .expect("extend");
    assert!(all.get::<bool>("same").expect("same table"));
    let dst: Table = all.get("dst").expect("the target list");
    assert_eq!(dst.raw_len(), 3);
    assert_eq!(dst.get::<i64>(3).expect("third item"), 3);

    let sliced: Table = lua
        .load("return d.list.extend({ 0 }, { 1, 2, 3, 4 }, 2, 3)")
        .eval()
        .expect("extend a slice");
    assert_eq!(sliced.raw_len(), 3);
    assert_eq!(sliced.get::<i64>(2).expect("second item"), 2);
    assert_eq!(sliced.get::<i64>(3).expect("third item"), 3);

    let empty: Table = lua
        .load("return d.list.extend({ 1 }, {})")
        .eval()
        .expect("extend with nothing");
    assert_eq!(empty.raw_len(), 1);
}

/// `extend` refuses non-tables and out-of-range bounds.
#[test]
fn extend_rejects_bad_arguments() {
    let lua = lua();

    for invalid in [
        "return d.list.extend(nil, { 1 })",
        "return d.list.extend({ 1 }, 'nope')",
        "return d.list.extend({ 1 }, { 2, 3 }, 0)",
        "return d.list.extend({ 1 }, { 2, 3 }, 2, 1)",
        "return d.list.extend({ 1 }, { 2, 3 }, 1, 3)",
        "return d.list.extend({ 1 }, { 2, 3 }, 1.5)",
        "return d.list.extend({ 1 }, { a = 1 })",
    ] {
        assert!(
            lua.load(invalid).eval::<Table>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `slice` returns a new list and leaves the source untouched.
#[test]
fn slice_returns_a_new_list() {
    let lua = lua();

    let full: Table = lua
        .load("return d.list.slice({ 1, 2, 3 })")
        .eval()
        .expect("slice all");
    assert_eq!(full.raw_len(), 3);

    let partial: Table = lua
        .load("return d.list.slice({ 1, 2, 3, 4 }, 2, 3)")
        .eval()
        .expect("slice a range");
    assert_eq!(partial.raw_len(), 2);
    assert_eq!(partial.get::<i64>(1).expect("first item"), 2);

    let untouched: bool = lua
        .load("local src = { 1, 2, 3 }; local out = d.list.slice(src, 2); out[1] = 99; return src[2] == 2")
        .eval()
        .expect("the source is untouched");
    assert!(untouched);

    let empty: Table = lua
        .load("return d.list.slice({})")
        .eval()
        .expect("slice an empty list");
    assert_eq!(empty.raw_len(), 0);
}

/// `contains` compares values, including `false`.
#[test]
fn contains_finds_values() {
    let lua = lua();

    let found: bool = lua
        .load("return d.list.contains({ 'rock', 'pop' }, 'pop')")
        .eval()
        .expect("contains");
    assert!(found);

    let missing: bool = lua
        .load("return d.list.contains({ 'rock', 'pop' }, 'classical')")
        .eval()
        .expect("contains");
    assert!(!missing);

    let false_found: bool = lua
        .load("return d.list.contains({ true, false }, false)")
        .eval()
        .expect("contains false");
    assert!(false_found);
}

/// `filter` keeps list order and passes `(item, index)`.
#[test]
fn filter_keeps_order_and_passes_the_index() {
    let lua = lua();

    let evens: Table = lua
        .load("return d.list.filter({ 1, 2, 3, 4, 5, 6 }, function(v) return v % 2 == 0 end)")
        .eval()
        .expect("filter");
    assert_eq!(evens.raw_len(), 3);
    assert_eq!(evens.get::<i64>(1).expect("first"), 2);
    assert_eq!(evens.get::<i64>(3).expect("third"), 6);

    let odd_indexes: Table = lua
        .load("return d.list.filter({ 'a', 'b', 'c', 'd' }, function(_, i) return i % 2 == 1 end)")
        .eval()
        .expect("filter by index");
    assert_eq!(odd_indexes.raw_len(), 2);
    assert_eq!(odd_indexes.get::<String>(2).expect("second"), "c");

    let none: Table = lua
        .load("return d.list.filter({ 1, 2 }, function() return false end)")
        .eval()
        .expect("filter everything out");
    assert_eq!(none.raw_len(), 0);
}

/// `map` keeps positions and refuses a `nil` result, so a hole cannot appear
/// silently.
#[test]
fn map_keeps_positions_and_rejects_nil() {
    let lua = lua();

    let doubled: Table = lua
        .load("return d.list.map({ 1, 2, 3 }, function(v) return v * 2 end)")
        .eval()
        .expect("map");
    assert_eq!(doubled.raw_len(), 3);
    assert_eq!(doubled.get::<i64>(2).expect("second"), 4);

    let with_index: Table = lua
        .load("return d.list.map({ 'a', 'b' }, function(v, i) return v .. i end)")
        .eval()
        .expect("map with the index");
    assert_eq!(with_index.get::<String>(2).expect("second"), "b2");

    let err = lua
        .load("return d.list.map({ 1, 2 }, function(v) if v == 2 then return nil end return v end)")
        .eval::<Table>()
        .expect_err("a nil result must fail");
    assert!(
        format!("{err}").contains("returned nil"),
        "unexpected error: {err}"
    );
}

/// `flatten` unrolls nested lists and keeps non-list tables as values.
#[test]
fn flatten_unrolls_nested_lists() {
    let lua = lua();

    let flat: Table = lua
        .load("return d.list.flatten({ 1, { 2, { 3, 4 } }, 5 })")
        .eval()
        .expect("flatten");
    assert_eq!(flat.raw_len(), 5);
    assert_eq!(flat.get::<i64>(3).expect("third"), 3);

    let empty_sublists: Table = lua
        .load("return d.list.flatten({ 1, {}, 2, { {} }, 3 })")
        .eval()
        .expect("flatten empty sublists");
    assert_eq!(empty_sublists.raw_len(), 3);

    let keeps_maps: Table = lua
        .load("return d.list.flatten({ 1, { a = 2 } })")
        .eval()
        .expect("flatten a map");
    assert_eq!(keeps_maps.raw_len(), 2);
    let map: Table = keeps_maps.get(2).expect("the map is a value");
    assert_eq!(map.get::<i64>("a").expect("map field"), 2);
}

/// `unique` returns a new deduplicated list and never mutates its input.
#[test]
fn unique_returns_a_new_deduplicated_list() {
    let lua = lua();

    let deduped: Table = lua
        .load("return d.list.unique({ 1, 2, 1, 3, 2 })")
        .eval()
        .expect("unique");
    assert_eq!(deduped.raw_len(), 3);
    assert_eq!(deduped.get::<i64>(3).expect("third"), 3);

    let untouched: bool = lua
        .load("local src = { 1, 2, 1 }; d.list.unique(src); return #src == 3")
        .eval()
        .expect("the source is untouched");
    assert!(untouched);

    let by_field: Table = lua
        .load(
            "return d.list.unique({ { id = 1, tag = 'a' }, { id = 2, tag = 'b' }, { id = 1, tag = 'c' } }, 'id')",
        )
        .eval()
        .expect("unique by field");
    assert_eq!(by_field.raw_len(), 2);
    let first: Table = by_field.get(1).expect("first item");
    assert_eq!(first.get::<String>("tag").expect("tag"), "a");

    let by_function: Table = lua
        .load("return d.list.unique({ 'aa', 'ab', 'bc' }, function(v) return v:sub(1, 1) end)")
        .eval()
        .expect("unique by function");
    assert_eq!(by_function.raw_len(), 2);

    let nil_keys_kept: Table = lua
        .load("return d.list.unique({ { a = 1 }, { b = 2 } }, 'missing')")
        .eval()
        .expect("unique with nil keys");
    assert_eq!(nil_keys_kept.raw_len(), 2);
}

/// `sum` adds numbers directly or through a mapper.
#[test]
fn sum_adds_numbers_and_mapped_values() {
    let lua = lua();

    let plain: i64 = lua
        .load("return d.list.sum({ 1, 2, 3 })")
        .eval()
        .expect("sum");
    assert_eq!(plain, 6);

    let mapped: i64 = lua
        .load("return d.list.sum({ { n = 2 }, { n = 3 } }, function(x) return x.n end)")
        .eval()
        .expect("sum with a mapper");
    assert_eq!(mapped, 5);

    let empty: i64 = lua.load("return d.list.sum({})").eval().expect("sum");
    assert_eq!(empty, 0);

    assert!(
        lua.load("return d.list.sum({ 'x' })")
            .eval::<i64>()
            .is_err()
    );
}

/// `d.list.bisect` is gone, so a config cannot depend on it.
#[test]
fn removed_helpers_are_absent() {
    let lua = lua();

    let found = crate::tests::removed_names(&lua, "list", &["bisect"]);

    assert!(found.is_empty(), "unexpected: {found:?}");
}
