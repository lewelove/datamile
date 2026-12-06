//! `d.get` behaviour: dot paths, varargs and array indexes.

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
        empty_string = "",
        zero = 0,
        disabled = false
    }
"#;

/// One dot path, several varargs and a mix of both reach the same value.
#[test]
fn reads_dot_paths_varargs_and_array_indexes() {
    let lua = lua();

    let dot_path: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.album.title')"
        ))
        .eval()
        .expect("dot path");
    assert_eq!(dot_path, "Selected Ambient Works");

    let varargs: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata', 'album', 'artist')"
        ))
        .eval()
        .expect("varargs");
    assert_eq!(varargs, "Aphex Twin");

    let mixed: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.album', 'title')"
        ))
        .eval()
        .expect("mixed");
    assert_eq!(mixed, "Selected Ambient Works");

    let numeric: String = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.tracks', 2, 'title')"
        ))
        .eval()
        .expect("numeric index");
    assert_eq!(numeric, "Tha");

    let numeric_in_path: i64 = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.tracks.1.duration')"
        ))
        .eval()
        .expect("numeric path segment");
    assert_eq!(numeric_in_path, 294);
}

/// A missing step, a non-table root and a call with no path all return `nil`.
#[test]
fn returns_nil_when_it_cannot_resolve() {
    let lua = lua();

    let missing: Option<String> = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.nonexistent.field')"
        ))
        .eval()
        .expect("missing step");
    assert!(missing.is_none());

    let past_a_leaf: Option<i64> = lua
        .load(format!(
            "{SAMPLE}\nreturn d.get(sample, 'metadata.album.title', 'deeper')"
        ))
        .eval()
        .expect("step past a leaf");
    assert!(past_a_leaf.is_none());

    let nil_root: Option<String> = lua
        .load("return d.get(nil, 'metadata.album.title')")
        .eval()
        .expect("nil root");
    assert!(nil_root.is_none());

    let no_path: Option<String> = lua
        .load(format!("{SAMPLE}\nreturn d.get(sample)"))
        .eval()
        .expect("no path");
    assert!(no_path.is_none());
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
        .load("local flags = { false, true }; return d.get(flags, 1)")
        .eval()
        .expect("false in a list");
    assert!(!in_list);
}

/// A dot path segment that is a whole number indexes the array part first and
/// falls back to the string key. A separate vararg keeps its own type.
#[test]
fn coerces_numeric_dot_segments() {
    let lua = lua();

    let setup = "local t = { outer = { [1] = 'array', ['1'] = 'string' } }";

    let from_array: String = lua
        .load(format!("{setup}; return d.get(t, 'outer.1')"))
        .eval()
        .expect("numeric segment");
    assert_eq!(from_array, "array");

    let from_string_key: String = lua
        .load(format!("{setup}; return d.get(t, 'outer', '1')"))
        .eval()
        .expect("string vararg");
    assert_eq!(from_string_key, "string");

    let from_numeric_key: String = lua
        .load(format!("{setup}; return d.get(t, 'outer', 1)"))
        .eval()
        .expect("numeric vararg");
    assert_eq!(from_numeric_key, "array");

    let fallback: String = lua
        .load("local t = { outer = { ['2'] = 'string' } }; return d.get(t, 'outer.2')")
        .eval()
        .expect("string fallback");
    assert_eq!(fallback, "string");
}
