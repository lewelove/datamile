//! `d.get` behaviour: one strict path, string or list, read literally.

use crate::tests::lua;

const SAMPLE: &str = r#"
    local sample = {
        metadata = {
            album = {
                title = "Selected Ambient Works",
                artist = "Aphex Twin"
            },
            tracks = {
                { title = "Xtal", duration = 294 },
                { title = "Tha", duration = 546 }
            }
        },
        ["release-group"] = { id = "mbid" },
        empty_string = "",
        zero = 0,
        disabled = false
    }
"#;

/// Reads one path and expects the call to fail.
fn error(path: &str) -> String {
    let lua = lua();
    let err = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample, {path})"))
        .eval::<mlua::Value>()
        .expect_err("the path must be rejected");

    err.to_string()
}

/// A missing path and an empty list both mean "the target itself". This keeps
/// `d.get(target, path)` total for an optional path.
#[test]
fn nil_and_empty_paths_return_the_target() {
    let lua = lua();

    let without_path: bool = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample) == sample"))
        .eval()
        .expect("no path");
    assert!(without_path);

    let empty_list: bool = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample, {{}}) == sample"))
        .eval()
        .expect("empty list");
    assert!(empty_list);
}

/// A dot string reads keys and turns a positive integer segment into a number.
/// A hyphen stays part of the key, so an external document reads naturally.
#[test]
fn dot_strings_read_keys_and_positive_indexes() {
    let lua = lua();

    let title: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.album.title')"
        ))
        .eval()
        .expect("dot path");
    assert_eq!(title, "Selected Ambient Works");

    let second: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.tracks.2.title')"
        ))
        .eval()
        .expect("numeric segment");
    assert_eq!(second, "Tha");

    let hyphen: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'release-group.id')"
        ))
        .eval()
        .expect("hyphenated key");
    assert_eq!(hyphen, "mbid");
}

/// The same path text reads the same value every time it is used. The second
/// read reuses the steps the first read parsed, so a mistake there would return
/// a different value or `nil` instead of the field.
#[test]
fn the_same_path_reads_the_same_value_twice() {
    let lua = lua();
    let chunk = format!("{SAMPLE}\nreturn d.get(sample, 'metadata.tracks.2.title')");

    for read in 1..=2 {
        let title: String = lua.load(&chunk).eval().expect("dot path");
        assert_eq!(title, "Tha", "read {read}");
    }
}

/// A malformed path fails on every call, not just the first. A remembered bad
/// path would turn a loud error into a silent `nil` the second time a hook ran.
#[test]
fn a_malformed_path_keeps_failing() {
    let lua = lua();
    let chunk = format!("{SAMPLE}\nreturn d.get(sample, 'a..b')");

    for call in 1..=2 {
        let err = lua
            .load(&chunk)
            .eval::<mlua::Value>()
            .expect_err("a bad path must fail on every call");
        assert!(err.to_string().contains("d.get"), "call {call}: {err}");
    }
}

/// A list path keeps working after a string path has been read. The two forms
/// share one reader, so a memo for the string form must not touch the list
/// form.
#[test]
fn a_list_path_still_works_after_a_string_path() {
    let lua = lua();

    let from_string: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.tracks.2.title')"
        ))
        .eval()
        .expect("string path");
    assert_eq!(from_string, "Tha");

    let from_list: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, {{ 'metadata', 'tracks', 2, 'title' }})"
        ))
        .eval()
        .expect("list path");
    assert_eq!(from_list, "Tha");
}

/// A numeric dot segment reads the array key only. It never falls back to the
/// string key, so `"1"` and `1` stay two different keys.
#[test]
fn numeric_dot_segments_do_not_fall_back_to_string_keys() {
    let lua = lua();

    let array: String = lua
        .load("local t = { ['1'] = 'string', [1] = 'array' }; return d.get(t, '1')")
        .eval()
        .expect("numeric segment");
    assert_eq!(array, "array");

    let missing: Option<String> = lua
        .load("local t = { ['2'] = 'string' }; return d.get(t, '2')")
        .eval()
        .expect("numeric segment without an array key");
    assert!(missing.is_none());
}

/// A list path indexes each step literally. A numeric string reads the string
/// key, a number reads the array key, and a key may contain a dot.
#[test]
fn list_paths_use_literal_keys_without_fallback() {
    let lua = lua();

    let string_key: String = lua
        .load("local t = { ['1'] = 'string', [1] = 'number' }; return d.get(t, { '1' })")
        .eval()
        .expect("string key");
    assert_eq!(string_key, "string");

    let number_key: String = lua
        .load("local t = { ['1'] = 'string', [1] = 'number' }; return d.get(t, { 1 })")
        .eval()
        .expect("number key");
    assert_eq!(number_key, "number");

    let dotted_key: String = lua
        .load("local t = { ['a.b'] = 'dotted' }; return d.get(t, { 'a.b' })")
        .eval()
        .expect("dotted key");
    assert_eq!(dotted_key, "dotted");
}

/// Malformed syntax fails even when the target is `nil`, so a typo never hides
/// behind a silent `nil`.
#[test]
fn malformed_paths_fail_before_the_target_is_read() {
    for path in [
        "''",
        "'.a'",
        "'a.'",
        "'a..b'",
        "'a.0'",
        "'a.01'",
        "'a.00'",
        "'a.9007199254740992'",
        "'a.99999999999999999999999999'",
        "''",
        "{ '' }",
        "{ 0 }",
        "{ -1 }",
        "{ 1.5 }",
        "{ {} }",
        "{ a = 1 }",
        "7",
    ] {
        let message = error(path);
        assert!(message.contains("d.get"), "error for {path}: {message}");
    }

    let lua = lua();
    let nil_target = lua
        .load("return d.get(nil, 'a..b')")
        .eval::<mlua::Value>()
        .expect_err("a bad path fails before the target is read");
    assert!(nil_target.to_string().contains("d.get"));

    let too_many = lua
        .load("return d.get(nil, 'a', 'b')")
        .eval::<mlua::Value>()
        .expect_err("a third argument must be rejected");
    assert!(too_many.to_string().contains("at most 2 arguments"));
}

/// A missing step and a step past a leaf return `nil`; a valid path on a
/// `nil` target is still `nil`.
#[test]
fn missing_steps_return_nil() {
    let lua = lua();

    let missing: Option<String> = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.nonexistent.field')"
        ))
        .eval()
        .expect("missing step");
    assert!(missing.is_none());

    let past_a_leaf: Option<String> = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.album.title.deeper')"
        ))
        .eval()
        .expect("step past a leaf");
    assert!(past_a_leaf.is_none());

    let nil_target: Option<String> = lua
        .load("return d.get(nil, 'metadata.album.title')")
        .eval()
        .expect("nil target");
    assert!(nil_target.is_none());
}

/// `false`, `0` and `""` are real values and come back unchanged.
#[test]
fn preserves_false_zero_and_empty_string() {
    let lua = lua();

    let disabled: bool = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample, 'disabled')"))
        .eval()
        .expect("false value");
    assert!(!disabled);

    let zero: i64 = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample, 'zero')"))
        .eval()
        .expect("zero value");
    assert_eq!(zero, 0);

    let empty: String = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample, 'empty_string')"))
        .eval()
        .expect("empty string value");
    assert_eq!(empty, "");

    let in_list: bool = lua
        .load("local flags = { false, true }; return d.get(flags, { 1 })")
        .eval()
        .expect("false in a list");
    assert!(!in_list);
}
