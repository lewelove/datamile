//! `d.fn` behaviour: presence, coalescing and strict kind checks.

use mlua::Lua;

use crate::tests::lua;

/// Runs `d.fn.check(value, kind)` and reports whether it returned a value.
fn accepts(lua: &Lua, value: &str, kind: &str) -> bool {
    let code = format!("return d.fn.check({value}, '{kind}') ~= nil");

    lua.load(&code).eval().expect("check the value")
}

/// Runs `d.fn.check(value, kind)` and reports whether it failed.
fn rejects(lua: &Lua, value: &str, kind: &str) -> bool {
    let code = format!("return d.fn.check({value}, '{kind}')");

    lua.load(&code).eval::<mlua::Value>().is_err()
}

/// `present` returns a real value and refuses blank input.
#[test]
fn present_keeps_real_values_and_refuses_blank_ones() {
    let lua = lua();

    let text: String = lua
        .load("return d.fn.present('hello')")
        .eval()
        .expect("present a string");
    assert_eq!(text, "hello");

    let number: f64 = lua
        .load("return d.fn.present(123)")
        .eval()
        .expect("present a number");
    assert!((number - 123.0).abs() < f64::EPSILON);

    for blank in [
        "return d.fn.present('')",
        "return d.fn.present('  ')",
        "return d.fn.present(nil)",
        "return d.fn.present({})",
    ] {
        let result = lua.load(blank).eval::<mlua::Value>();
        assert!(result.is_err(), "{blank} must fail");
    }

    let custom: String = lua
        .load("local ok, err = pcall(d.fn.present, nil, 'title is required'); return err")
        .eval()
        .expect("read the error");
    assert!(custom.contains("title is required"));
}

/// `coalesce` skips blanks but keeps `false`, which is a real value.
#[test]
fn coalesce_skips_blanks_and_keeps_false() {
    let lua = lua();

    let first: String = lua
        .load("return d.fn.coalesce('', nil, 'first', 'second')")
        .eval()
        .expect("coalesce");
    assert_eq!(first, "first");

    let from_table: String = lua
        .load("return d.fn.coalesce({}, '', 'from_table')")
        .eval()
        .expect("coalesce past an empty table");
    assert_eq!(from_table, "from_table");

    let none: Option<String> = lua
        .load("return d.fn.coalesce('', nil, {})")
        .eval()
        .expect("coalesce all blanks");
    assert!(none.is_none());

    let kept_false: bool = lua
        .load("return d.fn.coalesce(nil, false, true)")
        .eval()
        .expect("coalesce keeps false");
    assert!(!kept_false);
}

/// `nil` and `""` mean "not set" for every kind and pass through as `nil`.
#[test]
fn check_passes_nil_and_empty_string_through() {
    let lua = lua();

    for kind in [
        "string", "number", "integer", "boolean", "table", "list", "dict", "datetime",
        "path", "url",
    ] {
        let code = format!(
            "return d.fn.check(nil, '{kind}') == nil and d.fn.check('', '{kind}') == nil"
        );
        let passed: bool = lua.load(&code).eval().expect("check the passthrough");
        assert!(
            passed,
            "kind {kind} must pass nil and the empty string through"
        );
    }
}

/// Scalar kinds accept exactly their own Lua type.
#[test]
fn check_validates_scalar_kinds() {
    let lua = lua();

    assert!(accepts(&lua, "'text'", "string"));
    assert!(rejects(&lua, "42", "string"));

    assert!(accepts(&lua, "42", "number"));
    assert!(accepts(&lua, "1.5", "number"));
    assert!(accepts(&lua, "1.5", "float"));
    assert!(rejects(&lua, "'42'", "number"));

    assert!(accepts(&lua, "true", "boolean"));
    assert!(rejects(&lua, "0", "boolean"));

    assert!(accepts(&lua, "{}", "table"));
    assert!(rejects(&lua, "1", "table"));
}

/// Number kinds reject `NaN` and both infinities, and `integer` rejects
/// fractional values.
#[test]
fn check_rejects_non_finite_and_fractional_numbers() {
    let lua = lua();

    assert!(rejects(&lua, "0/0", "number"));
    assert!(rejects(&lua, "math.huge", "number"));
    assert!(rejects(&lua, "-math.huge", "float"));

    assert!(accepts(&lua, "2", "integer"));
    assert!(accepts(&lua, "2.0", "integer"));
    assert!(rejects(&lua, "2.5", "integer"));
    assert!(rejects(&lua, "0/0", "integer"));
}

/// List kinds accept contiguous 1-based sequences only.
#[test]
fn check_validates_list_and_array_kinds() {
    let lua = lua();

    for kind in ["list", "array"] {
        assert!(
            accepts(&lua, "{ 1, 2, 3 }", kind),
            "{kind} takes a sequence"
        );
        assert!(accepts(&lua, "{}", kind), "{kind} takes an empty table");
        assert!(rejects(&lua, "{ a = 1 }", kind), "{kind} refuses a map");
        assert!(
            rejects(&lua, "{ [1] = 'a', [3] = 'c' }", kind),
            "{kind} refuses a hole"
        );
    }
}

/// Dict kinds accept maps, `{}` and `d.tbl.empty_dict()`, but not a non-empty
/// list.
#[test]
fn check_validates_dict_and_object_kinds() {
    let lua = lua();

    for kind in ["dict", "object"] {
        assert!(accepts(&lua, "{}", kind), "{kind} takes an empty table");
        assert!(accepts(&lua, "{ a = 1 }", kind), "{kind} takes a map");
        assert!(
            accepts(&lua, "d.tbl.empty_dict()", kind),
            "{kind} takes an empty dict marker"
        );
        assert!(rejects(&lua, "{ 1 }", kind), "{kind} refuses a list");
    }
}

/// Datetime kinds accept ISO 8601 dates and RFC 3339 timestamps only, with real
/// calendar and clock bounds.
#[test]
fn check_validates_datetime_kind() {
    let lua = lua();

    for valid in [
        "'2024-02-29'",
        "'2024-06-01T12:00:00Z'",
        "'2024-06-01t12:00:00.123Z'",
        "'2024-06-01 12:00:00+02:00'",
        "'2024-12-31T23:59:60Z'",
    ] {
        assert!(accepts(&lua, valid, "datetime"), "{valid} must pass");
    }

    for invalid in [
        "'2023-02-29'",
        "'2024-13-01'",
        "'2024-00-10'",
        "'2024-04-31'",
        "'2024-01-01T24:00:00Z'",
        "'2024-01-01T00:60:00Z'",
        "'2024-01-01T00:00:61Z'",
        "'2024-1-1'",
        "'2024-01-01T00:00:00'",
        "'yesterday'",
    ] {
        assert!(rejects(&lua, invalid, "datetime"), "{invalid} must fail");
    }
}

/// Path kinds accept non-empty strings without an interior NUL byte.
#[test]
fn check_validates_path_kind() {
    let lua = lua();

    assert!(accepts(&lua, "'/music/album.flac'", "path"));
    assert!(accepts(&lua, "'relative/file.flac'", "path"));
    assert!(rejects(&lua, "'bad' .. string.char(0) .. 'path'", "path"));
}

/// Url kinds need a scheme, `://` and a non-empty authority, or the `file:///`
/// form, and never accept whitespace or control characters.
#[test]
fn check_validates_url_kind() {
    let lua = lua();

    assert!(accepts(&lua, "'https://example.com/a?b=c'", "url"));
    assert!(accepts(&lua, "'ftp://host'", "url"));
    assert!(accepts(&lua, "'file:///etc/hosts'", "url"));

    assert!(rejects(&lua, "'example.com'", "url"));
    assert!(rejects(&lua, "'https://'", "url"));
    assert!(rejects(&lua, "'https://exa mple.com'", "url"));
    assert!(rejects(&lua, "'1http://host'", "url"));
    assert!(rejects(&lua, "'https://host' .. string.char(10)", "url"));
}

/// An unknown kind fails loudly instead of passing every value, even when the
/// value is blank.
#[test]
fn check_rejects_unknown_kinds() {
    let lua = lua();

    for code in [
        "return d.fn.check('value', 'bogus')",
        "return d.fn.check(nil, 'bogus')",
        "return d.fn.check('', 'bogus')",
        "return d.fn.check('value', nil)",
    ] {
        let err = lua
            .load(code)
            .eval::<mlua::Value>()
            .expect_err("an unknown kind must fail");

        assert!(
            format!("{err}").contains("unknown kind"),
            "{code} gave an unexpected error: {err}"
        );
    }
}
