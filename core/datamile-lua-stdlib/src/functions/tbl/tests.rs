//! `d.tbl` behaviour: data-first helpers over key-value maps.

use mlua::Table;

use crate::tests::lua;

/// `extend` merges shallowly and honours the `force`, `keep` and `error` modes.
#[test]
fn extend_merges_shallowly() {
    let lua = lua();

    let forced: Table = lua
        .load("return d.tbl.extend('force', { a = 1, b = 2 }, { b = 3, c = 4 })")
        .eval()
        .expect("force merge");
    assert_eq!(forced.get::<i64>("a").expect("a"), 1);
    assert_eq!(forced.get::<i64>("b").expect("b"), 3);
    assert_eq!(forced.get::<i64>("c").expect("c"), 4);

    let kept: Table = lua
        .load("return d.tbl.extend('keep', { a = 1, b = 2 }, { b = 3, c = 4 })")
        .eval()
        .expect("keep merge");
    assert_eq!(kept.get::<i64>("b").expect("b"), 2);
    assert_eq!(kept.get::<i64>("c").expect("c"), 4);

    let many: Table = lua
        .load("return d.tbl.extend('force', { a = 1 }, nil, { b = 2 }, { c = 3 }, { a = 9 })")
        .eval()
        .expect("merge many tables");
    assert_eq!(many.get::<i64>("a").expect("a"), 9);
    assert_eq!(many.get::<i64>("c").expect("c"), 3);

    let empty: Table = lua
        .load("return d.tbl.extend('force')")
        .eval()
        .expect("merge nothing");
    assert_eq!(empty.raw_len(), 0);

    let fresh: Table = lua
        .load("local src = { a = 10 }; local out = d.tbl.extend('force', src); out.a = 20; return { src = src.a, out = out.a }")
        .eval()
        .expect("the source stays untouched");
    assert_eq!(fresh.get::<i64>("src").expect("src"), 10);
    assert_eq!(fresh.get::<i64>("out").expect("out"), 20);

    let custom: Table = lua
        .load("return d.tbl.extend(function(k, v1, v2) return (v1 or 0) + v2 end, { a = 10 }, { a = 5 })")
        .eval()
        .expect("custom resolver");
    assert_eq!(custom.get::<i64>("a").expect("a"), 15);
}

/// `extend` refuses an unknown mode, a conflict in `error` mode and a non-table
/// source.
#[test]
fn extend_rejects_bad_arguments() {
    let lua = lua();

    for invalid in [
        "return d.tbl.extend('invalid_mode', { a = 1 })",
        "return d.tbl.extend('error', { a = 1 }, { a = 2 })",
        "return d.tbl.extend('force', { a = 1 }, 123)",
        "return d.tbl.extend('force', 'bad_string')",
        "return d.tbl.extend(nil, { a = 1 })",
    ] {
        assert!(
            lua.load(invalid).eval::<Table>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `deep_extend` merges nested maps and replaces a list instead of joining it.
#[test]
fn deep_extend_merges_nested_maps() {
    let lua = lua();

    let merged: Table = lua
        .load(
            r"
            local t1 = { nested = { a = 1, list = { 1, 2 }, deeper = { x = 10 } } }
            local t2 = { nested = { b = 2, list = { 3 }, deeper = { y = 20 } } }
            local t3 = { nested = { deeper = { z = 30 } } }
            return d.tbl.deep_extend('force', t1, t2, t3)
            ",
        )
        .eval()
        .expect("deep merge");

    let nested: Table = merged.get("nested").expect("nested");
    assert_eq!(nested.get::<i64>("a").expect("a"), 1);
    assert_eq!(nested.get::<i64>("b").expect("b"), 2);

    let deeper: Table = nested.get("deeper").expect("deeper");
    assert_eq!(deeper.get::<i64>("x").expect("x"), 10);
    assert_eq!(deeper.get::<i64>("z").expect("z"), 30);

    let list: Table = nested.get("list").expect("list");
    assert_eq!(list.raw_len(), 1, "a list is a value, not a merge target");
    assert_eq!(list.get::<i64>(1).expect("list item"), 3);

    let into_empty: Table = lua
        .load("return d.tbl.deep_extend('force', { a = {} }, { a = { b = 1 } })")
        .eval()
        .expect("merge into an empty map");
    let a: Table = into_empty.get("a").expect("a");
    assert_eq!(a.get::<i64>("b").expect("b"), 1);

    assert!(
        lua.load("return d.tbl.deep_extend('error', { nested = { a = 1 } }, { nested = { a = 2 } })")
            .eval::<Table>()
            .is_err()
    );
}

/// `contains` compares values and accepts a predicate through `opts`.
#[test]
fn contains_checks_values_and_predicates() {
    let lua = lua();

    let found: bool = lua
        .load("return d.tbl.contains({ genre = 'ambient', year = 2024 }, 'ambient')")
        .eval()
        .expect("contains a value");
    assert!(found);

    let missing: bool = lua
        .load("return d.tbl.contains({ genre = 'ambient' }, 'classical')")
        .eval()
        .expect("missing value");
    assert!(!missing);

    let false_found: bool = lua
        .load("return d.tbl.contains({ true, false }, false)")
        .eval()
        .expect("contains false");
    assert!(false_found);

    let by_predicate: bool = lua
        .load("return d.tbl.contains({ 10, 20, 30 }, function(v) return v > 25 end, { predicate = true })")
        .eval()
        .expect("predicate");
    assert!(by_predicate);

    let non_table: bool = lua
        .load("return d.tbl.contains('not_table', 'a')")
        .eval()
        .expect("non-table");
    assert!(!non_table);
}

/// `contains` rejects an unknown `opts` key and a non-function predicate.
#[test]
fn contains_rejects_bad_options() {
    let lua = lua();

    for invalid in [
        "return d.tbl.contains({ 1 }, 1, { predicat = true })",
        "return d.tbl.contains({ 1 }, 1, { predicate = 'yes' })",
        "return d.tbl.contains({ 1 }, 'not_fn', { predicate = true })",
        "return d.tbl.contains({ 1 }, 1, true)",
        "return d.tbl.contains(nil, 1, { bogus = 1 })",
    ] {
        assert!(
            lua.load(invalid).eval::<bool>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `filter` and `map` take `(tbl, fn)`, pass `(value, key)` and keep the keys.
#[test]
fn filter_and_map_keep_keys() {
    let lua = lua();

    let filtered: Table = lua
        .load("return d.tbl.filter({ a = 1, b = 2, c = 3 }, function(v) return v % 2 == 1 end)")
        .eval()
        .expect("filter");
    assert_eq!(filtered.get::<i64>("a").expect("a"), 1);
    assert_eq!(filtered.get::<i64>("c").expect("c"), 3);
    assert!(filtered.get::<Option<i64>>("b").expect("b").is_none());

    let by_key: Table = lua
        .load("return d.tbl.filter({ a = 1, b = 2 }, function(_, k) return k == 'b' end)")
        .eval()
        .expect("filter by key");
    assert_eq!(by_key.get::<i64>("b").expect("b"), 2);
    assert!(by_key.get::<Option<i64>>("a").expect("a").is_none());

    let mapped: Table = lua
        .load(
            "return d.tbl.map({ a = 1, b = 2 }, function(v, k) return k .. '=' .. v end)",
        )
        .eval()
        .expect("map");
    assert_eq!(mapped.get::<String>("a").expect("a"), "a=1");
    assert_eq!(mapped.get::<String>("b").expect("b"), "b=2");

    let dropped: Table = lua
        .load("return d.tbl.map({ a = 'keep', b = 'drop' }, function(v) if v == 'drop' then return nil end return v end)")
        .eval()
        .expect("map with a nil result");
    assert_eq!(dropped.get::<String>("a").expect("a"), "keep");
    assert!(dropped.get::<Option<String>>("b").expect("b").is_none());
}

/// `filter` and `map` refuse a non-function or a non-table.
#[test]
fn filter_and_map_reject_bad_arguments() {
    let lua = lua();

    for invalid in [
        "return d.tbl.filter('not_fn', { 1, 2 })",
        "return d.tbl.filter(function() return true end, 123)",
        "return d.tbl.map('not_fn', { a = 1 })",
        "return d.tbl.map(function(v) return v end, 'bad')",
        "return d.tbl.filter({ 1 }, nil)",
    ] {
        assert!(
            lua.load(invalid).eval::<Table>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `keys`, `values`, `count` and `isempty` describe a map accurately.
#[test]
fn inspection_counts_entries() {
    let lua = lua();

    let count: i64 = lua
        .load("return d.tbl.count({ x = 1, y = 2, 100 })")
        .eval()
        .expect("count");
    assert_eq!(count, 3);

    let empty_count: i64 = lua
        .load("return d.tbl.count({})")
        .eval()
        .expect("count an empty map");
    assert_eq!(empty_count, 0);

    let is_empty: bool = lua
        .load("return d.tbl.isempty({})")
        .eval()
        .expect("isempty");
    assert!(is_empty);

    let not_empty: bool = lua
        .load("return d.tbl.isempty({ key = 'value' })")
        .eval()
        .expect("isempty");
    assert!(!not_empty);

    let non_table: bool = lua
        .load("return d.tbl.isempty('string')")
        .eval()
        .expect("isempty on a string");
    assert!(!non_table);

    let keys: Table = lua
        .load("return d.tbl.keys({ first = 1, second = 2 })")
        .eval()
        .expect("keys");
    assert_eq!(keys.raw_len(), 2);

    let values: Table = lua
        .load("return d.tbl.values({ a = 10, b = 20 })")
        .eval()
        .expect("values");
    assert_eq!(values.raw_len(), 2);

    for invalid in [
        "return d.tbl.count('not_a_table')",
        "return d.tbl.keys(12345)",
        "return d.tbl.values(nil)",
    ] {
        assert!(
            lua.load(invalid).eval::<mlua::Value>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `islist` accepts contiguous 1-based sequences only, and treats an
/// `empty_dict` as a map.
#[test]
fn islist_accepts_sequences_only() {
    let lua = lua();

    let cases = [
        ("d.tbl.islist({ 'a', 'b', 'c' })", true),
        ("d.tbl.islist({})", true),
        ("d.tbl.islist({ 'single' })", true),
        ("d.tbl.islist({ [1] = 'a', [3] = 'c' })", false),
        ("d.tbl.islist({ [0] = 'a', [1] = 'b' })", false),
        ("d.tbl.islist({ key = 'val' })", false),
        ("d.tbl.islist({ 1, 2, tag = 'value' })", false),
        ("d.tbl.islist(12345)", false),
        ("d.tbl.islist(nil)", false),
        ("d.tbl.islist(d.tbl.empty_dict())", false),
    ];

    for (expression, expected) in cases {
        let got: bool = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("islist");
        assert_eq!(got, expected, "{expression}");
    }
}

/// `empty_dict` marks a table as a map and the marker clears on the first
/// write.
#[test]
fn empty_dict_marks_an_empty_map() {
    let lua = lua();

    let marked: bool = lua
        .load("return not d.tbl.islist(d.tbl.empty_dict())")
        .eval()
        .expect("the marker is a map");
    assert!(marked);

    let becomes_list: bool = lua
        .load("local t = d.tbl.empty_dict(); t[1] = 'x'; return d.tbl.islist(t)")
        .eval()
        .expect("writing a key clears the marker");
    assert!(becomes_list);

    let fresh: bool = lua
        .load("local a = d.tbl.empty_dict(); local b = d.tbl.empty_dict(); return a ~= b")
        .eval()
        .expect("each call makes a new table");
    assert!(fresh);
}

/// `invert` returns a new value-to-key map, errors on a collision and leaves the
/// input alone.
#[test]
fn invert_returns_a_new_map() {
    let lua = lua();

    let inverted: Table = lua
        .load("return d.tbl.invert({ a = 1, b = 2 })")
        .eval()
        .expect("invert");
    assert_eq!(inverted.get::<String>(1).expect("1"), "a");
    assert_eq!(inverted.get::<String>(2).expect("2"), "b");

    let untouched: bool = lua
        .load("local src = { a = 1 }; d.tbl.invert(src); return src[1] == nil")
        .eval()
        .expect("the source is untouched");
    assert!(untouched);

    let err = lua
        .load("return d.tbl.invert({ a = 1, b = 1 })")
        .eval::<Table>()
        .expect_err("a collision must fail");
    assert!(
        format!("{err}").contains("already maps to"),
        "unexpected error: {err}"
    );
}

/// `copy` and `deepcopy` duplicate a table at their own depth.
#[test]
fn copy_and_deepcopy_duplicate_tables() {
    let lua = lua();

    let shallow: bool = lua
        .load("local src = { nested = { a = 1 } }; local out = d.tbl.copy(src); return out ~= src and out.nested == src.nested")
        .eval()
        .expect("shallow copy");
    assert!(shallow);

    let deep: bool = lua
        .load("local src = { nested = { a = 1 } }; local out = d.tbl.deepcopy(src); return out ~= src and out.nested ~= src.nested and out.nested.a == 1")
        .eval()
        .expect("deep copy");
    assert!(deep);

    let primitive: i64 = lua
        .load("return d.tbl.deepcopy(42)")
        .eval()
        .expect("copy a primitive");
    assert_eq!(primitive, 42);

    let cycle: bool = lua
        .load("local a = { name = 'cycle' }; a.self = a; local b = d.tbl.deepcopy(a); return b.self == b")
        .eval()
        .expect("copy a cycle");
    assert!(cycle);

    assert!(
        lua.load("return d.tbl.copy('not a table')")
            .eval::<Table>()
            .is_err()
    );
}

/// `deep_equal` compares nested values and survives cycles.
#[test]
fn deep_equal_compares_nested_values() {
    let lua = lua();

    let same: bool = lua
        .load("return d.tbl.deep_equal({ a = 1, nested = { b = 2 } }, { a = 1, nested = { b = 2 } })")
        .eval()
        .expect("equal maps");
    assert!(same);

    let different: bool = lua
        .load("return d.tbl.deep_equal({ a = 1 }, { a = 2 })")
        .eval()
        .expect("different maps");
    assert!(!different);

    let different_keys: bool = lua
        .load("return d.tbl.deep_equal({ a = 1 }, { b = 1 })")
        .eval()
        .expect("different keys");
    assert!(!different_keys);

    let primitives: bool = lua
        .load("return d.tbl.deep_equal(100, 100) and not d.tbl.deep_equal(100, 200)")
        .eval()
        .expect("primitives");
    assert!(primitives);

    let mixed_types: bool = lua
        .load("return d.tbl.deep_equal({ a = 1 }, 'string')")
        .eval()
        .expect("mixed types");
    assert!(!mixed_types);

    let cycle: bool = lua
        .load("local a = { name = 'x' }; a.self = a; local b = { name = 'x' }; b.self = b; return d.tbl.deep_equal(a, b)")
        .eval()
        .expect("cycles");
    assert!(cycle);
}

/// `spairs` sorts mixed integer and string keys instead of crashing on a type
/// comparison.
#[test]
fn spairs_sorts_mixed_keys() {
    let lua = lua();

    let order: String = lua
        .load(
            r"
            local out = {}
            for k in d.tbl.spairs({ b = 1, [10] = 2, a = 3, [2] = 4 }) do
                out[#out + 1] = tostring(k)
            end
            return table.concat(out, ',')
            ",
        )
        .eval()
        .expect("sorted keys");
    assert_eq!(order, "2,10,a,b");

    let values: String = lua
        .load(
            r"
            local out = {}
            for _, v in d.tbl.spairs({ b = 'one', a = 'two' }) do
                out[#out + 1] = v
            end
            return table.concat(out, ',')
            ",
        )
        .eval()
        .expect("sorted values");
    assert_eq!(values, "two,one");

    for invalid in [
        "return d.tbl.spairs('not a table')",
        "return d.tbl.spairs({ [{}] = 1 })",
        "return d.tbl.spairs({ [{}] = 1, a = 2 })",
    ] {
        assert!(
            lua.load(invalid).eval::<mlua::Value>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// The replaced helpers are gone, so a config cannot depend on them.
#[test]
fn removed_helpers_are_absent() {
    let lua = lua();

    let found = crate::tests::removed_names(
        &lua,
        "tbl",
        &["get", "isarray", "isnil", "add_reverse_lookup", "flatten"],
    );

    assert!(found.is_empty(), "unexpected: {found:?}");
}
