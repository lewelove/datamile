//! `d.fs` behaviour: pure paths, traversal, readers and the host hooks.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use mlua::{Lua, Table};

use crate::tests::{lua, path_string};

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
) -> mlua::Result<serde_json::Value> {
    Ok(serde_json::json!({ "from": "hook" }))
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create the parent");
    }

    fs::write(path, content).expect("write the file");
}

/// A VM whose execution working directory is `dir`.
fn lua_in(dir: &Path) -> Lua {
    let lua = lua();
    crate::set_working_dir(&lua, dir).expect("set working dir");

    lua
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

/// `abspath` resolves a relative path against the execution working directory.
///
/// A new VM uses the process directory until a host sets another base, and a
/// restored base takes effect again. This catches abspath reading the process
/// directory after a host set the working directory.
#[test]
fn abspath_uses_the_execution_working_directory() {
    let lua = lua();
    let process_dir = std::env::current_dir().expect("read the process directory");

    let got = string_list(&lua, "return { d.fs.abspath('relative/file.flac') }");
    assert_eq!(
        PathBuf::from(&got[0]),
        process_dir.join("relative/file.flac")
    );

    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    crate::set_working_dir(&lua, &work).expect("set working dir");

    let got = string_list(&lua, "return { d.fs.abspath('relative/file.flac') }");
    assert_eq!(PathBuf::from(&got[0]), work.join("relative/file.flac"));

    crate::set_working_dir(&lua, &process_dir).expect("restore working dir");
    let got = string_list(&lua, "return { d.fs.abspath('relative/file.flac') }");
    assert_eq!(
        PathBuf::from(&got[0]),
        process_dir.join("relative/file.flac")
    );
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
    let canon_home = home.canonicalize().unwrap_or(home);

    assert_eq!(PathBuf::from(got), canon_home.join("music"));
}

/// `abspath` resolves a relative or tilde `opts.cwd` against the execution
/// working directory, and keeps `~user` literal.
///
/// This catches an `opts.cwd` that uses the process directory or expands
/// another user's home.
#[test]
fn abspath_resolves_relative_and_tilde_cwd() {
    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    let lua = lua();
    crate::set_working_dir(&lua, &work).expect("set working dir");

    let relative: String = lua
        .load("return d.fs.abspath('x', { cwd = 'rel' })")
        .eval()
        .expect("relative cwd");
    assert_eq!(PathBuf::from(relative), work.join("rel/x"));

    let parent: String = lua
        .load("return d.fs.abspath('x', { cwd = '../out' })")
        .eval()
        .expect("parent cwd");
    let parent_dir = work
        .parent()
        .expect("parent dir")
        .canonicalize()
        .unwrap_or_else(|_| work.parent().expect("parent dir").to_path_buf());
    assert_eq!(PathBuf::from(parent), parent_dir.join("out/x"));

    let tilde_user: String = lua
        .load("return d.fs.abspath('x', { cwd = '~user' })")
        .eval()
        .expect("tilde user cwd");
    assert_eq!(PathBuf::from(tilde_user), work.join("~user/x"));

    if let Some(home) = dirs::home_dir() {
        let canon_home = home.canonicalize().unwrap_or(home);
        let got: String = lua
            .load("return d.fs.abspath('x', { cwd = '~' })")
            .eval()
            .expect("tilde cwd");
        assert_eq!(PathBuf::from(got), canon_home.join("x"));

        let absent = format!(".datamile-absent-cwd-{}", std::process::id());
        if !canon_home.join(&absent).exists() {
            let got: String = lua
                .load(format!(
                    "return d.fs.abspath('x', {{ cwd = '~/{absent}' }})"
                ))
                .eval()
                .expect("tilde sub cwd");
            assert_eq!(PathBuf::from(got), canon_home.join(&absent).join("x"));
        }
    }
}

/// `relpath` returns a subpath only when the target is inside the base, and a
/// mixed absolute and relative pair returns `nil` without reading the working
/// directory.
///
/// This catches a string helper that resolves a relative side against the
/// execution working directory.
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

    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    crate::set_working_dir(&lua, &work).expect("set working dir");

    for code in [
        "return d.fs.relpath('music', '/music/01.flac')",
        "return d.fs.relpath('/music', '01.flac')",
    ] {
        let mixed: Option<String> = lua.load(code).eval().expect("mixed relpath");
        assert!(mixed.is_none(), "{code}: a mixed pair must return nil");
    }
}

/// `parents` resolves `start` against the execution working directory and
/// iterates its absolute parent directories up to the root.
///
/// A blank start yields no parent. This catches a parents iterator that returns
/// relative entries or keeps climbing past the root.
#[test]
fn parents_iterates_absolute_parents_up_to_the_root() {
    let lua = lua();

    let absolute: Vec<String> = lua
        .load(
            "local out = {}; for parent in d.fs.parents('/a/b/c/file.txt') do out[#out + 1] = parent end; return out",
        )
        .eval()
        .expect("parents");
    assert_eq!(absolute, ["/a/b/c", "/a/b", "/a", "/"]);

    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    crate::set_working_dir(&lua, &work).expect("set working dir");

    let relative: Vec<String> = lua
        .load(
            "local out = {}; for parent in d.fs.parents('a/b/c/file.txt') do out[#out + 1] = parent end; return out",
        )
        .eval()
        .expect("parents");

    let mut expected: Vec<String> = ["a/b/c", "a/b", "a"]
        .iter()
        .map(|part| path_string(&work.join(part)))
        .collect();
    expected.push(path_string(&work));
    let mut cursor = work.parent();
    while let Some(path) = cursor {
        expected.push(path_string(path));
        cursor = path.parent();
    }
    assert_eq!(relative, expected);

    let blank: i64 = lua
        .load("local n = 0; for _ in d.fs.parents('  ') do n = n + 1 end; return n")
        .eval()
        .expect("blank parents");
    assert_eq!(blank, 0);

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

/// Relative `d.fs` readers resolve from the execution working directory, `~`
/// expands to home, and `~user` stays a relative name.
///
/// This catches a reader that still uses the process directory or expands a
/// named user's home.
#[test]
fn fs_reads_resolve_from_the_execution_working_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let work = base.join("work");
    write(&work.join("file.txt"), "content");
    write(&base.join("sibling.txt"), "sibling");

    let lua = lua_in(&work);

    let text: String = lua
        .load("return d.fs.read('file.txt')")
        .eval()
        .expect("read the relative file");
    assert_eq!(text, "content");

    let sibling: String = lua
        .load("return d.fs.read('../sibling.txt')")
        .eval()
        .expect("read through the parent segment");
    assert_eq!(sibling, "sibling");

    let exists: bool = lua
        .load("return d.fs.exists('file.txt')")
        .eval()
        .expect("exists");
    assert!(exists);

    let missing: Option<String> = lua
        .load("return d.fs.read('missing.txt')")
        .eval()
        .expect("missing read");
    assert!(missing.is_none());

    if let Some(home) = dirs::home_dir()
        && home.is_dir()
    {
        let home_exists: bool = lua
            .load("return d.fs.exists('~')")
            .eval()
            .expect("exists at home");
        assert!(home_exists);
    }

    let tilde_user: Option<String> = lua
        .load("return d.fs.read('~user/file.txt')")
        .eval()
        .expect("tilde user read");
    assert!(
        tilde_user.is_none(),
        "~user must stay a relative path under the working directory"
    );
}

/// Existing paths canonicalize symlinks before the read, `on_read`, and the
/// memo key.
///
/// This catches a read that keeps the link path in the hook or caches the
/// symlink and its target as two entries.
#[test]
fn symlinks_canonicalize_before_reads_hooks_and_memo_keys() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let real = base.join("real");
    fs::create_dir_all(&real).expect("create real dir");
    write(&real.join("data.json"), r#"{"v":1}"#);
    write(&real.join("note.txt"), "note");
    symlink(real.join("data.json"), base.join("data-link.json")).expect("link json");
    symlink(real.join("note.txt"), base.join("note-link.txt")).expect("link note");

    let lua = lua_in(&base);
    crate::enable_memo(&lua);
    lua.set_app_data(Seen(PathBuf::new()));
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record),
            ..crate::FsHooks::default()
        },
    );

    let note: String = lua
        .load("return d.fs.read('note-link.txt')")
        .eval()
        .expect("read the link");
    assert_eq!(note, "note");
    {
        let seen = lua.app_data_ref::<Seen>().expect("the hook must run");
        assert_eq!(
            seen.0,
            real.join("note.txt")
                .canonicalize()
                .expect("canonical note")
        );
    }

    let first: Table = lua
        .load("return d.fs.read_json('data-link.json')")
        .eval()
        .expect("read the linked json");
    assert_eq!(first.get::<i64>("v").expect("v"), 1);
    {
        let seen = lua.app_data_ref::<Seen>().expect("the hook must run");
        assert_eq!(
            seen.0,
            real.join("data.json")
                .canonicalize()
                .expect("canonical json")
        );
    }

    write(&real.join("data.json"), r#"{"v":2}"#);
    let second: Table = lua
        .load("return d.fs.read_json('real/data.json')")
        .eval()
        .expect("read the target json");
    assert_eq!(
        second.get::<i64>("v").expect("v"),
        1,
        "the link and the target share one memo key"
    );
}

/// An object reader fails on a broken symlink with the path, while a missing
/// path still returns nil.
///
/// This catches a broken link that reads as a missing file because `exists`
/// follows the link and reports false.
#[test]
fn object_readers_fail_on_broken_symlink_and_return_nil_for_missing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let link = base.join("broken.json");
    symlink(base.join("missing.json"), &link).expect("broken link");

    let lua = lua_in(&base);

    for reader in ["read_json", "read_toml"] {
        let error = lua
            .load(format!("return d.fs.{reader}('broken.json')"))
            .eval::<mlua::Value>()
            .expect_err("a broken symlink must fail");
        assert!(
            error.to_string().contains(&link.display().to_string()),
            "{reader} error must name the path: {error}"
        );

        let missing: mlua::Value = lua
            .load(format!("return d.fs.{reader}('absent.json')"))
            .eval()
            .expect("a missing path returns nil");
        assert!(matches!(missing, mlua::Value::Nil));
    }
}

/// A missing path resolves its canonical existing prefix plus the missing
/// suffix, reaches `on_read` with that path, is never memoized, and takes the
/// missing result of each call.
///
/// This catches a missing path that stays relative, caches a nil value, or
/// turns a missing traversal into an error.
#[test]
fn missing_paths_resolve_the_existing_prefix_and_are_not_memoized() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let real = base.join("real");
    fs::create_dir(&real).expect("create real dir");
    symlink(&real, base.join("alias")).expect("link the dir");

    let lua = lua_in(&base);
    crate::enable_memo(&lua);
    lua.set_app_data(Deps::default());
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record_existing),
            ..crate::FsHooks::default()
        },
    );

    let missing: mlua::Value = lua
        .load("return d.fs.read_json('alias/new/data.json')")
        .eval()
        .expect("a missing read returns nil");
    assert!(matches!(missing, mlua::Value::Nil));

    {
        let deps = lua.app_data_ref::<Deps>().expect("the hook must run");
        let expected = real
            .canonicalize()
            .expect("canonical real dir")
            .join("new/data.json");
        assert_eq!(deps.visited, vec![expected]);
        assert!(deps.existing.is_empty());
    }

    let checks = lua
        .load(
            r"
            local missing = 'alias/missing-dir'
            return {
                exists = d.fs.exists(missing),
                read = d.fs.read(missing),
                lines = #d.fs.read_lines(missing),
                dotenv = d.fs.read_dotenv(missing),
                files = #d.fs.files(missing),
                dirs = #d.fs.dirs(missing),
                roots = #d.fs.roots(missing, 'album.toml'),
            }
            ",
        )
        .eval::<Table>()
        .expect("missing path checks");
    assert!(!checks.get::<bool>("exists").expect("exists"));
    assert!(checks.get::<mlua::Value>("read").expect("read").is_nil());
    assert!(
        checks
            .get::<mlua::Value>("dotenv")
            .expect("dotenv")
            .is_nil()
    );
    assert_eq!(checks.get::<i64>("lines").expect("lines"), 0);
    assert_eq!(checks.get::<i64>("files").expect("files"), 0);
    assert_eq!(checks.get::<i64>("dirs").expect("dirs"), 0);
    assert_eq!(checks.get::<i64>("roots").expect("roots"), 0);

    write(&real.join("new/data.json"), r#"{"v":2}"#);
    let created: Table = lua
        .load("return d.fs.read_json('alias/new/data.json')")
        .eval()
        .expect("read the created file");
    assert_eq!(
        created.get::<i64>("v").expect("v"),
        2,
        "a missing path must not cache a nil result"
    );
}

/// A blank path skips the path steps, calls no read hook, and takes each
/// call's absent or blank result.
///
/// This catches a blank path that resolves against the working directory or
/// reads a file with a blank name.
#[test]
fn blank_paths_skip_the_path_steps_and_use_each_call_absent_result() {
    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    write(&work.join(" "), "a file named space");

    let lua = lua_in(&work);
    lua.set_app_data(Deps::default());
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record_existing),
            ..crate::FsHooks::default()
        },
    );

    let results = lua
        .load(
            r"
            return {
                exists_nil = d.fs.exists(nil),
                exists_empty = d.fs.exists(''),
                exists_blank = d.fs.exists('   '),
                read_nil = d.fs.read(nil),
                read_empty = d.fs.read(''),
                read_blank = d.fs.read('   '),
                lines_nil = #d.fs.read_lines(nil),
                lines_blank = #d.fs.read_lines('   '),
                dotenv_empty = d.fs.read_dotenv(''),
                json_empty = d.fs.read_json(''),
                json_blank = d.fs.read_json('   '),
                toml_blank = d.fs.read_toml('   '),
                files_empty = #d.fs.files(''),
                files_blank = #d.fs.files('   '),
                dirs_blank = #d.fs.dirs('   '),
                abs_empty = d.fs.abspath(''),
                abs_blank = d.fs.abspath('   '),
            }
            ",
        )
        .eval::<Table>()
        .expect("blank path results");

    for key in ["exists_nil", "exists_empty", "exists_blank"] {
        assert!(!results.get::<bool>(key).expect(key), "{key}");
    }
    for key in [
        "read_nil",
        "read_empty",
        "read_blank",
        "dotenv_empty",
        "json_empty",
        "json_blank",
        "toml_blank",
    ] {
        assert!(
            results.get::<mlua::Value>(key).expect(key).is_nil(),
            "{key}"
        );
    }
    for key in [
        "lines_nil",
        "lines_blank",
        "files_empty",
        "files_blank",
        "dirs_blank",
    ] {
        assert_eq!(results.get::<i64>(key).expect(key), 0, "{key}");
    }
    let work_text = path_string(&work);
    assert_eq!(
        results.get::<String>("abs_empty").expect("abs_empty"),
        work_text
    );
    assert_eq!(
        results.get::<String>("abs_blank").expect("abs_blank"),
        work_text
    );

    {
        let deps = lua.app_data_ref::<Deps>().expect("Deps must be installed");
        assert!(
            deps.visited.is_empty(),
            "a blank path must not call on_read: {:?}",
            deps.visited
        );
    }

    for code in [
        "return d.fs.roots('', 'album.toml')",
        "return d.fs.roots('   ', 'album.toml')",
    ] {
        assert!(lua.load(code).eval::<Table>().is_err(), "{code} must fail");
    }

    let blank_parents: i64 = lua
        .load("local n = 0; for _ in d.fs.parents('   ') do n = n + 1 end; return n")
        .eval()
        .expect("blank parents");
    assert_eq!(blank_parents, 0);
}

/// Traversal returns absolute lexical entry paths, keeps symlink entry names,
/// and resolves `roots` to canonical directories.
///
/// This catches a walk that returns relative paths, rewrites a symlink entry
/// to its target, or leaves duplicate roots for symlink aliases.
#[test]
fn traversal_returns_absolute_entries_and_canonical_roots() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let real = base.join("real");
    fs::create_dir_all(&real).expect("create real dir");
    write(&real.join("a.flac"), "a");
    write(&real.join("album.toml"), "marker");
    symlink(real.join("a.flac"), real.join("link.flac")).expect("link file");
    symlink(&real, base.join("alias")).expect("link dir");

    let lua = lua_in(&base);

    let files = string_list(
        &lua,
        "return d.fs.files('real', { paths_only = true, ext = 'flac' })",
    );
    let canon_real = real.canonicalize().expect("canonical real dir");
    assert_eq!(
        files,
        vec![
            path_string(&canon_real.join("a.flac")),
            path_string(&canon_real.join("link.flac")),
        ]
    );

    let dirs = string_list(&lua, "return d.fs.dirs('.', { paths_only = true })");
    assert_eq!(
        dirs,
        vec![
            path_string(&base.join("alias")),
            path_string(&base.join("real")),
        ]
    );

    let roots = string_list(&lua, "return d.fs.roots('.', 'album.toml')");
    assert_eq!(roots, vec![path_string(&canon_real)]);
}

/// The replaced walkers are gone, so a config cannot depend on them.
#[test]
fn removed_helpers_are_absent() {
    let lua = lua();

    let found =
        crate::tests::removed_names(&lua, "fs", &["dir", "find", "root", "first"]);

    assert!(found.is_empty(), "unexpected: {found:?}");
}
