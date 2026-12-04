//! `d.fs` behaviour: pure paths, traversal, readers and the host hooks.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use mlua::{Lua, Table};

use crate::tests::lua;

/// Host state a hook writes, so a test can see what the hook saw.
struct Seen(PathBuf);

/// Paths a host hook visited, and the subset that existed on disk.
#[derive(Default)]
struct Deps {
    visited: Vec<PathBuf>,
    existing: HashSet<PathBuf>,
}

fn record(lua: &Lua, path: &Path) -> mlua::Result<()> {
    let Some(mut seen) = lua.app_data_mut::<Seen>() else {
        return Err(mlua::Error::RuntimeError(String::from(
            "the test must install Seen",
        )));
    };

    seen.0 = path.to_path_buf();

    Ok(())
}

/// Records every visited path, but only an existing file as a dependency.
fn record_existing(lua: &Lua, path: &Path) -> mlua::Result<()> {
    let Some(mut deps) = lua.app_data_mut::<Deps>() else {
        return Err(mlua::Error::RuntimeError(String::from(
            "the test must install Deps",
        )));
    };

    deps.visited.push(path.to_path_buf());
    if path.is_file() {
        deps.existing.insert(path.to_path_buf());
    }

    Ok(())
}

/// Hides the lock files a compile writes beside its sources.
fn hide_lock_files(_lua: &Lua, path: &Path) -> bool {
    !path.to_string_lossy().ends_with(".lock.json")
}

/// Hides a directory, so its whole subtree must disappear with it.
fn hide_named_dir(_lua: &Lua, path: &Path) -> bool {
    path.file_name().is_none_or(|name| name != "hidden")
}

/// Parses every object from the hook, so the disk content never wins.
#[allow(
    clippy::unnecessary_wraps,
    reason = "FsHooks::read_object is a fallible fn pointer, so a stub must keep the Result"
)]
fn stub_object(
    _lua: &Lua,
    _format: crate::ObjectFormat,
    _path: &Path,
    _canon: &Path,
) -> mlua::Result<serde_json::Value> {
    Ok(serde_json::json!({ "from": "hook" }))
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create the parent");
    }

    fs::write(path, content).expect("write the file");
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn string_list(lua: &Lua, code: &str) -> Vec<String> {
    lua.load(code).eval().expect("read the string list")
}

/// `basename` returns the last component and `dirname` the rest.
#[test]
fn basename_and_dirname_split_a_path() {
    let lua = lua();

    let cases = [
        ("d.fs.basename('/path/to/file.txt')", "file.txt"),
        ("d.fs.basename('/path/to/directory/')", ""),
        ("d.fs.basename('/')", ""),
        ("d.fs.basename('')", ""),
        ("d.fs.basename('/path/to/.hidden')", ".hidden"),
        ("d.fs.dirname('/path/to/file.txt')", "/path/to"),
        ("d.fs.dirname('/path/to/directory/')", "/path/to/directory"),
        ("d.fs.dirname('/file.txt')", "/"),
        ("d.fs.dirname('/')", "/"),
        ("d.fs.dirname('///')", "/"),
        ("d.fs.dirname('file.txt')", "."),
        ("d.fs.dirname('')", "."),
    ];

    for (expression, expected) in cases {
        let got: String = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("split the path");

        assert_eq!(got, expected, "{expression}");
    }
}

/// `joinpath` joins with one separator and ignores blank parts.
#[test]
fn joinpath_collapses_separators() {
    let lua = lua();

    let cases = [
        (
            "d.fs.joinpath('/music', 'Artist - Title', 'cover.jpg')",
            "/music/Artist - Title/cover.jpg",
        ),
        (
            "d.fs.joinpath('/music/', '//Artist/', '/01.flac')",
            "/music/Artist/01.flac",
        ),
        (
            "d.fs.joinpath('/music', '', 'Artist', nil, '02.flac')",
            "/music/Artist/02.flac",
        ),
        (
            "d.fs.joinpath('//server', 'share', 'music')",
            "//server/share/music",
        ),
        ("d.fs.joinpath('', nil, '')", ""),
    ];

    for (expression, expected) in cases {
        let got: String = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("join the path");

        assert_eq!(got, expected, "{expression}");
    }
}

/// `normalize` collapses `//`, `.` and `..` lexically.
#[test]
fn normalize_collapses_segments() {
    let lua = lua();

    let cases = [
        ("d.fs.normalize('/a/b/../c/./d')", "/a/c/d"),
        ("d.fs.normalize('/../../a')", "/a"),
        (
            "d.fs.normalize('//server/share/folder/../file.txt')",
            "//server/share/file.txt",
        ),
        ("d.fs.normalize('a/b/../c')", "a/c"),
        ("d.fs.normalize('')", ""),
        ("d.fs.normalize('/')", "/"),
        ("d.fs.normalize('~/dir', { expand_env = false })", "~/dir"),
    ];

    for (expression, expected) in cases {
        let got: String = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("normalize the path");

        assert_eq!(got, expected, "{expression}");
    }
}

/// `normalize` rejects an unknown option and a wrongly typed one.
#[test]
fn normalize_rejects_bad_options() {
    let lua = lua();

    for code in [
        "return d.fs.normalize('/a', { expand = false })",
        "return d.fs.normalize('/a', { expand_env = 'no' })",
        "return d.fs.normalize('/a', true)",
        "return d.fs.normalize('', { bogus = 1 })",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}

/// `abspath` resolves a relative path against the real process directory.
#[test]
fn abspath_uses_the_process_directory() {
    let lua = lua();

    let got = string_list(&lua, "return { d.fs.abspath('relative/file.flac') }");

    let expected = std::env::current_dir()
        .expect("read the process directory")
        .join("relative/file.flac");

    assert_eq!(PathBuf::from(&got[0]), expected);
}

/// `abspath` honours `opts.cwd` and rejects anything else in `opts`.
#[test]
fn abspath_honours_cwd_and_rejects_bad_options() {
    let lua = lua();

    let got: String = lua
        .load("return d.fs.abspath('file.flac', { cwd = '/music' })")
        .eval()
        .expect("resolve against cwd");
    assert_eq!(got, "/music/file.flac");

    let absolute: String = lua
        .load("return d.fs.abspath('/already/absolute', { cwd = '/music' })")
        .eval()
        .expect("keep an absolute path");
    assert_eq!(absolute, "/already/absolute");

    for code in [
        "return d.fs.abspath('x', { base = '/' })",
        "return d.fs.abspath('x', { cwd = 1 })",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}

/// `abspath` expands `$VAR` before it decides the path is absolute, so an env
/// path is never joined onto the directory.
#[test]
fn abspath_expands_environment_variables_before_joining() {
    let Some(home) = dirs::home_dir() else {
        return;
    };

    let lua = lua();
    let got: String = lua
        .load("return d.fs.abspath('$HOME/music')")
        .eval()
        .expect("abspath");

    assert_eq!(PathBuf::from(got), home.join("music"));
}

/// A relative `opts.cwd` is resolved too, so the result is always absolute.
#[test]
fn abspath_resolves_a_relative_cwd() {
    let lua = lua();
    let got: String = lua
        .load("return d.fs.abspath('x', { cwd = 'rel' })")
        .eval()
        .expect("abspath");

    let expected = std::env::current_dir().expect("read the process directory");
    assert_eq!(PathBuf::from(got), expected.join("rel/x"));
}

/// `relpath` returns a subpath only when the target is inside the base.
#[test]
fn relpath_returns_only_contained_subpaths() {
    let lua = lua();

    let cases = [
        (
            "d.fs.relpath('/music/Artist', '/music/Artist/album/01.flac')",
            Some("album/01.flac"),
        ),
        ("d.fs.relpath('/music/Artist', '/music/Artist')", Some(".")),
        ("d.fs.relpath('/', '/music/01.flac')", Some("music/01.flac")),
        (
            "d.fs.relpath('/music/Artist', '/music/Artist2/01.flac')",
            None,
        ),
        ("d.fs.relpath('/music/Artist', '/video/01.flac')", None),
    ];

    for (expression, expected) in cases {
        let got: Option<String> = lua
            .load(format!("return {expression}"))
            .eval()
            .expect("relpath");

        assert_eq!(got.as_deref(), expected, "{expression}");
    }

    let never_climbs: Option<String> = lua
        .load("return d.fs.relpath('/music/Artist', '/music/Artist/../../etc')")
        .eval()
        .expect("relpath");
    assert!(never_climbs.is_none(), "a `..` path must not resolve");
}

/// `parents` iterates the directories above a path and stops at the root.
#[test]
fn parents_iterates_up_to_the_root() {
    let lua = lua();

    let absolute: Vec<String> = lua
        .load(
            "local out = {}; for parent in d.fs.parents('/a/b/c/file.txt') do out[#out + 1] = parent end; return out",
        )
        .eval()
        .expect("parents");
    assert_eq!(absolute, ["/a/b/c", "/a/b", "/a", "/"]);

    let relative: Vec<String> = lua
        .load(
            "local out = {}; for parent in d.fs.parents('a/b/c/file.txt') do out[#out + 1] = parent end; return out",
        )
        .eval()
        .expect("parents");
    assert_eq!(relative, ["a/b/c", "a/b", "a"]);

    let at_root: i64 = lua
        .load("local count = 0; for _ in d.fs.parents('/') do count = count + 1 end; return count")
        .eval()
        .expect("parents of the root");
    assert_eq!(at_root, 0);
}

/// `files` lists stat entries in natural order and filters by extension.
#[test]
fn files_lists_stat_entries_in_natural_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("10.flac"), "ten");
    write(&dir.path().join("2.flac"), "two");
    write(&dir.path().join("cover.jpg"), "cover");

    let lua = lua();
    let code = format!(
        "return d.fs.files('{}', {{ ext = 'flac' }})",
        path_string(dir.path())
    );
    let files: Table = lua.load(&code).eval().expect("files");

    assert_eq!(files.raw_len(), 2);

    let first: Table = files.get(1).expect("the first entry");
    assert_eq!(first.get::<String>("name").expect("name"), "2.flac");
    assert_eq!(first.get::<String>("stem").expect("stem"), "2");
    assert_eq!(first.get::<String>("ext").expect("ext"), "flac");
    assert!(first.get::<u64>("byte_size").expect("size") > 0);
    assert!(
        first
            .get::<String>("path")
            .expect("path")
            .ends_with("2.flac")
    );
}

/// `files` recurses only when asked, and `paths_only` returns strings.
#[test]
fn files_recurses_only_when_asked() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("a.flac"), "a");
    write(&dir.path().join("nested/b.flac"), "b");

    let lua = lua();

    let flat = string_list(
        &lua,
        &format!(
            "return d.fs.files('{}', {{ paths_only = true }})",
            path_string(dir.path())
        ),
    );
    assert_eq!(flat.len(), 1);

    let deep = string_list(
        &lua,
        &format!(
            "return d.fs.files('{}', {{ recursive = true, paths_only = true }})",
            path_string(dir.path())
        ),
    );
    assert_eq!(deep.len(), 2);
}

/// `dirs` lists subdirectories, not files, and skips the walked root.
#[test]
fn dirs_lists_subdirectories() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("disc1/a.flac"), "a");
    write(&dir.path().join("disc2/b.flac"), "b");
    write(&dir.path().join("cover.jpg"), "cover");

    let lua = lua();
    let dirs: Table = lua
        .load(format!("return d.fs.dirs('{}')", path_string(dir.path())))
        .eval()
        .expect("dirs");

    assert_eq!(dirs.raw_len(), 2);
    let first: Table = dirs.get(1).expect("the first entry");
    assert_eq!(first.get::<String>("name").expect("name"), "disc1");
}

/// A refused entry disappears from `files` and `dirs`, and a refused directory
/// takes its whole subtree with it.
#[test]
fn traversal_honours_allow_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("cover.json"), "{}");
    write(&dir.path().join("01.flac"), "audio");
    write(&dir.path().join("album.lock.json"), "{}");
    write(&dir.path().join("hidden/secret.flac"), "audio");

    let lua = lua();
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            allow_entry: Some(hide_lock_files),
            ..crate::FsHooks::default()
        },
    );

    let files = string_list(
        &lua,
        &format!(
            "return d.fs.files('{}', {{ recursive = true, paths_only = true }})",
            path_string(dir.path())
        ),
    );
    assert_eq!(files.len(), 3, "unexpected: {files:?}");
    assert!(files.iter().all(|path| !path.ends_with(".lock.json")));

    let dirs: Vec<String> = lua
        .load(format!(
            "local out = {{}}; for _, entry in ipairs(d.fs.dirs('{}')) do out[#out + 1] = entry.name end; return out",
            path_string(dir.path())
        ))
        .eval()
        .expect("dirs");
    assert!(dirs.contains(&String::from("hidden")));

    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            allow_entry: Some(hide_named_dir),
            ..crate::FsHooks::default()
        },
    );

    let files = string_list(
        &lua,
        &format!(
            "return d.fs.files('{}', {{ recursive = true, paths_only = true }})",
            path_string(dir.path())
        ),
    );
    assert!(
        files.iter().all(|path| !path.contains("hidden")),
        "a hidden directory must hide its subtree: {files:?}"
    );
}

/// `roots` finds every directory holding a marker, naturally sorted.
#[test]
fn roots_finds_directories_by_marker() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("10/album.toml"), "marker");
    write(&dir.path().join("2/album.toml"), "marker");
    write(&dir.path().join("B/virtual.toml"), "marker");
    write(&dir.path().join("C/notes.txt"), "notes");

    let lua = lua();
    let found = string_list(
        &lua,
        &format!(
            "return d.fs.roots('{}', {{ 'album.toml', 'virtual.toml' }})",
            path_string(dir.path())
        ),
    );

    assert_eq!(found.len(), 3, "unexpected: {found:?}");
    assert!(found[0].ends_with("/2"), "unexpected: {found:?}");
    assert!(found[1].ends_with("/10"), "unexpected: {found:?}");
    assert!(found[2].ends_with("/B"), "unexpected: {found:?}");
}

/// By default `roots` keeps walking below a match; `prune` stops there.
#[test]
fn roots_prune_stops_below_a_match() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("A/album.toml"), "marker");
    write(&dir.path().join("A/Disc 1/album.toml"), "marker");
    write(&dir.path().join("B/album.toml"), "marker");

    let lua = lua();

    let all = string_list(
        &lua,
        &format!(
            "return d.fs.roots('{}', 'album.toml')",
            path_string(dir.path())
        ),
    );
    assert_eq!(all.len(), 3);

    let pruned = string_list(
        &lua,
        &format!(
            "return d.fs.roots('{}', 'album.toml', {{ prune = true }})",
            path_string(dir.path())
        ),
    );
    assert_eq!(pruned.len(), 2, "unexpected: {pruned:?}");
}

/// A marker may name a path below the walked directory.
#[test]
fn roots_matches_a_marker_with_a_path_separator() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("A/Info/meta.json"), "marker");
    write(&dir.path().join("B/notes.txt"), "notes");

    let lua = lua();
    let found = string_list(
        &lua,
        &format!(
            "return d.fs.roots('{}', 'Info/meta.json')",
            path_string(dir.path())
        ),
    );

    assert_eq!(found.len(), 1, "unexpected: {found:?}");
    assert!(found[0].ends_with("/A"), "unexpected: {found:?}");
}

/// `roots` honours `allow_entry`, so a hidden marker directory is not found.
#[test]
fn roots_honours_allow_entry() {
    let dir = tempfile::tempdir().expect("temp dir");
    write(&dir.path().join("A/album.toml"), "marker");
    write(&dir.path().join("B/album.lock.json"), "marker");

    let lua = lua();
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            allow_entry: Some(hide_lock_files),
            ..crate::FsHooks::default()
        },
    );

    let found = string_list(
        &lua,
        &format!(
            "return d.fs.roots('{}', 'album.lock.json')",
            path_string(dir.path())
        ),
    );
    assert!(found.is_empty(), "unexpected: {found:?}");
}

/// `files`, `dirs`, `roots` and `normalize` reject an unknown option key.
#[test]
fn traversal_rejects_unknown_options() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = path_string(dir.path());

    let lua = lua();

    for code in [
        format!("return d.fs.files('{root}', {{ recurse = true }})"),
        format!("return d.fs.files('{root}', {{ recursive = 'yes' }})"),
        format!("return d.fs.dirs('{root}', {{ path_only = true }})"),
        format!("return d.fs.dirs('{root}', {{ paths_only = 1 }})"),
        format!("return d.fs.files('{root}', {{ ext = {{ flac = true }} }})"),
        format!(
            "return d.fs.files('{root}', {{ ext = {{ [1] = 'flac', [3] = 'mp3' }} }})"
        ),
        format!("return d.fs.roots('{root}', 'album.toml', {{ pruned = true }})"),
        format!("return d.fs.roots('{root}', 'album.toml', {{ prune = 'yes' }})"),
        format!("return d.fs.roots('{root}', 'album.toml', true)"),
        format!("return d.fs.roots('{root}', {{ markers = {{ 'album.toml' }} }})"),
        format!("return d.fs.roots('{root}', '')"),
        format!("return d.fs.roots('{root}', '../album.toml')"),
        format!("return d.fs.roots('{root}', '/etc/passwd')"),
    ] {
        assert!(
            lua.load(&code).eval::<mlua::Value>().is_err(),
            "{code} must fail"
        );
    }
}

/// `read_lines` returns a pure 1-based array of trimmed, non-comment lines.
#[test]
fn read_lines_returns_a_clean_array() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("lines.txt");
    write(&path, "first\n# comment\n\n   \nsecond\n");

    let lua = lua();
    let lines: Vec<String> = lua
        .load(format!("return d.fs.read_lines('{}')", path_string(&path)))
        .eval()
        .expect("read lines");

    assert_eq!(lines, ["first", "second"]);

    let by_value: Option<i64> = lua
        .load(format!(
            "return d.fs.read_lines('{}')['first']",
            path_string(&path)
        ))
        .eval()
        .expect("read the reverse key");
    assert!(by_value.is_none(), "the array must have no reverse keys");
}

/// A missing file is an empty array, `nil` or `false`, never an error.
#[test]
fn missing_files_are_not_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = path_string(&dir.path().join("missing.txt"));

    let lua = lua();

    let lines: Table = lua
        .load(format!("return d.fs.read_lines('{missing}')"))
        .eval()
        .expect("read lines");
    assert_eq!(lines.raw_len(), 0);

    let text: Option<String> = lua
        .load(format!("return d.fs.read('{missing}')"))
        .eval()
        .expect("read");
    assert!(text.is_none());

    let exists: bool = lua
        .load(format!("return d.fs.exists('{missing}')"))
        .eval()
        .expect("exists");
    assert!(!exists);

    let dotenv: Option<Table> = lua
        .load(format!("return d.fs.read_dotenv('{missing}')"))
        .eval()
        .expect("read dotenv");
    assert!(dotenv.is_none());

    for reader in ["read_json", "read_toml"] {
        let value: Option<Table> = lua
            .load(format!("return d.fs.{reader}('{missing}')"))
            .eval()
            .expect("read the object");
        assert!(value.is_none(), "{reader} must return nil");
    }
}

/// `read_json` and `read_toml` accept any extension.
#[test]
fn object_readers_accept_any_extension() {
    let dir = tempfile::tempdir().expect("temp dir");
    let json = dir.path().join("data.txt");
    write(&json, r#"{"artist":"Sample"}"#);
    let toml = dir.path().join("data.conf");
    write(&toml, "artist = \"Sample\"\n");

    let lua = lua();

    let from_json: String = lua
        .load(format!(
            "return d.fs.read_json('{}').artist",
            path_string(&json)
        ))
        .eval()
        .expect("read json");
    assert_eq!(from_json, "Sample");

    let from_toml: String = lua
        .load(format!(
            "return d.fs.read_toml('{}').artist",
            path_string(&toml)
        ))
        .eval()
        .expect("read toml");
    assert_eq!(from_toml, "Sample");
}

/// An empty JSON object read from disk keeps the `empty_dict` marker.
#[test]
fn read_json_marks_an_empty_object() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("data.json");
    write(&path, r#"{"a":{}}"#);

    let lua = lua();
    let got: String = lua
        .load(format!(
            "return d.json.encode(d.fs.read_json('{}'))",
            path_string(&path)
        ))
        .eval()
        .expect("round trip");

    assert_eq!(got, r#"{"a":{}}"#);
}

/// `read_dotenv` parses variables and a missing file is `nil`.
#[test]
fn read_dotenv_parses_variables() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("vars.env");
    write(&path, "API_KEY=\"secret_123\"\nPORT=8080\n# comment\n");

    let lua = lua();
    let vars: Table = lua
        .load(format!("return d.fs.read_dotenv('{}')", path_string(&path)))
        .eval()
        .expect("read dotenv");

    assert_eq!(vars.get::<String>("API_KEY").expect("key"), "secret_123");
    assert_eq!(vars.get::<String>("PORT").expect("port"), "8080");
}

/// A path that exists but is not a readable file fails loudly instead of
/// looking like a missing file.
#[test]
fn reading_a_directory_fails_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let lua = lua();

    let code = format!("return d.fs.read_json('{}')", path_string(dir.path()));

    assert!(lua.load(&code).eval::<mlua::Value>().is_err());
}

/// A parse error in a reader is loud.
#[test]
fn readers_fail_loudly_on_bad_input() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bad_json = dir.path().join("bad.json");
    write(&bad_json, "{invalid_json");
    let bad_toml = dir.path().join("bad.toml");
    write(&bad_toml, "[album");

    let lua = lua();

    for (reader, path) in [("read_json", &bad_json), ("read_toml", &bad_toml)] {
        let code = format!("return d.fs.{reader}('{}')", path_string(path));
        assert!(
            lua.load(&code).eval::<mlua::Value>().is_err(),
            "{reader} must fail on bad input"
        );
    }
}

/// `on_read` runs before a read and sees the canonical path.
#[test]
fn on_read_runs_before_a_read() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("probe.txt");
    write(&path, "data");

    let lua = lua();
    lua.set_app_data(Seen(PathBuf::new()));
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record),
            ..crate::FsHooks::default()
        },
    );

    let text: String = lua
        .load(format!("return d.fs.read('{}')", path_string(&path)))
        .eval()
        .expect("read");
    assert_eq!(text, "data");

    let seen = lua.app_data_ref::<Seen>().expect("the hook must have run");
    assert_eq!(seen.0, path.canonicalize().expect("canonical path"));
}

/// A missing file reaches `on_read` but a host that records only existing files
/// keeps it out of the dependency set.
#[test]
fn a_missing_file_reaches_the_hook_but_is_not_a_dependency() {
    let dir = tempfile::tempdir().expect("temp dir");
    let missing = dir.path().join("missing.json");

    let lua = lua();
    lua.set_app_data(Deps::default());
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record_existing),
            ..crate::FsHooks::default()
        },
    );

    let value: Option<Table> = lua
        .load(format!(
            "return d.fs.read_json('{}')",
            path_string(&missing)
        ))
        .eval()
        .expect("read");
    assert!(value.is_none());

    let deps = lua.app_data_ref::<Deps>().expect("the hook must have run");
    assert_eq!(
        deps.visited.len(),
        1,
        "the hook must run for a missing file"
    );
    assert!(
        deps.existing.is_empty(),
        "a missing file is not a dependency"
    );
}

/// The `read_object` hook replaces the disk parse.
#[test]
fn the_read_object_hook_replaces_the_disk_parse() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("data.json");
    write(&path, r#"{"from":"disk"}"#);

    let lua = lua();
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            read_object: Some(stub_object),
            ..crate::FsHooks::default()
        },
    );

    let from: String = lua
        .load(format!(
            "return d.fs.read_json('{}').from",
            path_string(&path)
        ))
        .eval()
        .expect("read through the hook");

    assert_eq!(from, "hook");
}

/// The replaced walkers are gone, so a config cannot depend on them.
#[test]
fn removed_helpers_are_absent() {
    let lua = lua();

    let found =
        crate::tests::removed_names(&lua, "fs", &["dir", "find", "root", "first"]);

    assert!(found.is_empty(), "unexpected: {found:?}");
}
