//! The per-entity reader memo.

use std::fs;

use mlua::LuaSerdeExt;

use super::read_text;

/// A reader runs once per entity: editing the file mid-entity keeps returning
/// the first value until the memo is cleared.
#[test]
fn read_memoized_hits_until_cleared() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("value.txt");
    fs::write(&path, "first").expect("write the first value");

    let lua = super::lua();
    crate::enable_memo(&lua);

    assert_eq!(read_text(&lua, &path).expect("first read"), "first");

    fs::write(&path, "second").expect("write the second value");
    assert_eq!(
        read_text(&lua, &path).expect("cached read"),
        "first",
        "the memo keeps the first value"
    );

    crate::clear_memo(&lua);
    assert_eq!(read_text(&lua, &path).expect("fresh read"), "second");
}

/// Without [`crate::enable_memo`] every read recomputes, so the memo is truly
/// opt-in.
#[test]
fn read_memoized_without_a_memo_recomputes() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("value.txt");
    fs::write(&path, "first").expect("write the first value");

    let lua = super::lua();

    assert_eq!(read_text(&lua, &path).expect("first read"), "first");

    fs::write(&path, "second").expect("write the second value");
    assert_eq!(read_text(&lua, &path).expect("second read"), "second");
}

/// Two reader kinds share one file without sharing a memo entry, so an audio
/// reader and a text reader cannot poison each other.
#[test]
fn reader_kinds_do_not_share_memo_entries() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("shared.txt");
    fs::write(&path, "text").expect("write the file");

    let lua = super::lua();
    crate::enable_memo(&lua);

    let as_text = crate::read_memoized(&lua, "text", &path, |probe| {
        Ok::<String, anyhow::Error>(fs::read_to_string(probe)?)
    })
    .expect("text read");

    let as_length = crate::read_memoized(&lua, "length", &path, |probe| {
        Ok::<usize, anyhow::Error>(fs::read_to_string(probe)?.len())
    })
    .expect("length read");

    let text: String = lua.from_value(as_text).expect("text value");
    let length: usize = lua.from_value(as_length).expect("length value");

    assert_eq!(text, "text");
    assert_eq!(length, 4);
}
