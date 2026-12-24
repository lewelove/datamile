//! `d.str` behaviour: prefixes, trimming, escaping and splitting.

use mlua::Table;

use crate::tests::lua;

/// `startswith` and `endswith` compare exactly and accept the empty prefix.
#[test]
fn starts_and_ends_with_compare_exactly() {
    let lua = lua();

    let cases = [
        ("d.str.startswith('The Caretaker', 'The ')", true),
        ("d.str.startswith('Artist', 'Artist')", true),
        ("d.str.startswith('Artist', '')", true),
        ("d.str.startswith('hi', 'hello')", false),
        ("d.str.startswith('Aphex Twin', 'aphex')", false),
        ("d.str.endswith('track.flac', '.flac')", true),
        ("d.str.endswith('album', 'album')", true),
        ("d.str.endswith('track.flac', '')", true),
        ("d.str.endswith('a', 'aaa')", false),
        ("d.str.endswith('track.FLAC', '.flac')", false),
    ];

    for (expression, expected) in cases {
        let got: bool = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("compare the strings");
        assert_eq!(got, expected, "{expression}");
    }

    for invalid in [
        "return d.str.startswith(123, '1')",
        "return d.str.startswith('test', nil)",
        "return d.str.endswith({}, '.flac')",
        "return d.str.endswith('test', 123)",
    ] {
        assert!(
            lua.load(invalid).eval::<bool>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `trim` strips both ends across newlines, keeps inner whitespace, and stays
/// linear on a large whitespace run.
#[test]
fn trim_strips_both_ends() {
    let lua = lua();

    let cases = [
        ("  \\n\\t Aphex Twin \\t ", "Aphex Twin"),
        ("   Leading", "Leading"),
        ("Trailing   ", "Trailing"),
        ("  Multiple   Inner   Spaces  ", "Multiple   Inner   Spaces"),
        ("   \\t\\r\\n  ", ""),
        ("\\n a b \\r\\n", "a b"),
        ("a\\nb", "a\nb"),
        ("  \\n", ""),
        ("", ""),
    ];

    for (input, expected) in cases {
        let got: String = lua
            .load(format!("return d.str.trim('{input}')"))
            .eval()
            .expect("trim");
        assert_eq!(got, expected, "input {input:?}");
    }

    let large: String = lua
        .load(
            r#"
            local s = string.rep(" ", 50000) .. "content" .. string.rep(" \t\n ", 10000)
            return d.str.trim(s)
            "#,
        )
        .eval()
        .expect("trim a large run");
    assert_eq!(large, "content");

    assert!(lua.load("return d.str.trim(nil)").eval::<String>().is_err());
}

/// `pesc` escapes every Lua pattern special character and nothing else.
#[test]
fn pesc_escapes_pattern_characters() {
    let lua = lua();

    let escaped: String = lua
        .load("return d.str.pesc('100% [FLAC] (2024) + * ? ^ $ - .')")
        .eval()
        .expect("pesc");
    assert_eq!(escaped, "100%% %[FLAC%] %(2024%) %+ %* %? %^ %$ %- %.");

    let normal: String = lua
        .load("return d.str.pesc('normal_text_123')")
        .eval()
        .expect("pesc plain text");
    assert_eq!(normal, "normal_text_123");

    assert!(
        lua.load("return d.str.pesc(false)")
            .eval::<String>()
            .is_err()
    );
}

/// `uri_encode` percent-encodes every byte outside the RFC 3986 unreserved set.
#[test]
fn uri_encode_escapes_every_byte_outside_the_unreserved_set() {
    let lua = lua();

    let query: String = lua
        .load("return d.str.uri_encode('artist:\"Aphex Twin\" AND releasegroup:\"SAW 85-92\"')")
        .eval()
        .expect("encode the query");
    assert_eq!(
        query,
        "artist%3A%22Aphex%20Twin%22%20AND%20releasegroup%3A%22SAW%2085-92%22"
    );

    let unreserved: String = lua
        .load("return d.str.uri_encode('AZaz09-._~')")
        .eval()
        .expect("keep the unreserved set");
    assert_eq!(unreserved, "AZaz09-._~");

    let multibyte: String = lua
        .load("return d.str.uri_encode('‽')")
        .eval()
        .expect("encode multi-byte UTF-8");
    assert_eq!(multibyte, "%E2%80%BD");

    assert!(
        lua.load("return d.str.uri_encode(nil)")
            .eval::<String>()
            .is_err()
    );
}

/// `split` keeps empty segments by default and drops them with `trimempty`.
#[test]
fn split_keeps_or_drops_empty_segments() {
    let lua = lua();

    let basic: Table = lua
        .load("return d.str.split(':aa::b:', ':')")
        .eval()
        .expect("split");
    assert_eq!(basic.raw_len(), 5);
    assert_eq!(basic.get::<String>(1).expect("segment 1"), "");
    assert_eq!(basic.get::<String>(2).expect("segment 2"), "aa");
    assert_eq!(basic.get::<String>(3).expect("segment 3"), "");
    assert_eq!(basic.get::<String>(4).expect("segment 4"), "b");
    assert_eq!(basic.get::<String>(5).expect("segment 5"), "");

    let trimmed: Table = lua
        .load("return d.str.split('|x|y|z|', '|', { trimempty = true })")
        .eval()
        .expect("trimempty split");
    assert_eq!(trimmed.raw_len(), 3);
    assert_eq!(trimmed.get::<String>(1).expect("segment 1"), "x");
    assert_eq!(trimmed.get::<String>(3).expect("segment 3"), "z");
}

/// `split` honours the plain mode through `opts.plain`.
#[test]
fn split_honours_plain_mode() {
    let lua = lua();

    let plain: Table = lua
        .load("return d.str.split('x*yz*o', '*', { plain = true })")
        .eval()
        .expect("plain split");
    assert_eq!(plain.raw_len(), 3);
    assert_eq!(plain.get::<String>(2).expect("segment 2"), "yz");
}

/// An empty separator yields bytes, a missing separator yields the whole string
/// and an empty string yields one empty segment.
#[test]
fn split_handles_edge_separators() {
    let lua = lua();

    let chars: Table = lua
        .load("return d.str.split('abc', '')")
        .eval()
        .expect("byte split");
    assert_eq!(chars.raw_len(), 3);

    let no_match: Table = lua
        .load("return d.str.split('entire_string', ';')")
        .eval()
        .expect("no match");
    assert_eq!(no_match.raw_len(), 1);
    assert_eq!(
        no_match.get::<String>(1).expect("the whole string"),
        "entire_string"
    );

    let empty: Table = lua
        .load("return d.str.split('', ',')")
        .eval()
        .expect("empty string");
    assert_eq!(empty.raw_len(), 1);
    assert_eq!(empty.get::<String>(1).expect("empty segment"), "");

    let joined: String = lua
        .load("local out = ''; for s in d.str.gsplit('a,b,c', ',') do out = out .. s end; return out")
        .eval()
        .expect("gsplit iteration");
    assert_eq!(joined, "abc");
}

/// `gsplit` and `split` reject an unknown option key instead of silently
/// falling back to pattern matching.
#[test]
fn split_rejects_unknown_options() {
    let lua = lua();

    for invalid in [
        "return d.str.split('a.b', '.', { plian = true })",
        "return d.str.split('a.b', '.', { plain = 'yes' })",
        "return d.str.split('a.b', '.', { trimempty = 1 })",
        "return d.str.split('a.b', '.', 'plain')",
        "return d.str.split('a.b', '.', true)",
        "return d.str.gsplit('a.b', '.', { plain = true, extra = 1 })",
    ] {
        assert!(
            lua.load(invalid).eval::<mlua::Value>().is_err(),
            "{invalid} must fail"
        );
    }

    for invalid in [
        "return d.str.split(123, ',')",
        "return d.str.split('a,b', nil)",
    ] {
        assert!(
            lua.load(invalid).eval::<Table>().is_err(),
            "{invalid} must fail"
        );
    }
}

/// `word_count` counts whitespace-delimited tokens.
#[test]
fn word_count_counts_tokens() {
    let lua = lua();

    let cases = [
        ("Selected Ambient Works Volume II", 5),
        ("Aphex", 1),
        ("   \\t\\n ", 0),
        ("", 0),
    ];

    for (input, expected) in cases {
        let got: i64 = lua
            .load(format!("return d.str.word_count('{input}')"))
            .eval()
            .expect("word count");
        assert_eq!(got, expected, "input {input:?}");
    }

    assert!(
        lua.load("return d.str.word_count(123)")
            .eval::<i64>()
            .is_err()
    );
}

/// Only a leading digit run is an integer; `"disc2"` has none.
#[test]
fn leading_int_reads_only_a_leading_run() {
    let lua = lua();

    let cases = [
        ("03 - Title.flac", Some(3i64)),
        ("3/12", Some(3)),
        ("disc2", None),
        ("  12abc", Some(12)),
    ];

    for (input, expected) in cases {
        let got: Option<i64> = lua
            .load(format!("return d.str.leading_int('{input}')"))
            .eval()
            .expect("leading integer");
        assert_eq!(got, expected, "input {input:?}");
    }
}

/// The Neovim cursor-math helpers are gone, so a config cannot depend on them.
#[test]
fn removed_helpers_are_absent() {
    let lua = lua();

    let found = crate::tests::removed_names(
        &lua,
        "str",
        &[
            "utf_pos",
            "byteindex",
            "utfindex",
            "utf_start",
            "utf_end",
            "stricmp",
        ],
    );

    assert!(found.is_empty(), "unexpected: {found:?}");
}
