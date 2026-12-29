#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

use anyhow::Result as AnyResult;
use mlua::{Function, Lua, Table, Value};
use walkdir::{DirEntry, WalkDir};

use crate::{FsHooks, ObjectFormat, serde_lua};

const LUA_FS: &str = include_str!("mod.lua");

/// Which entry table [`entry_table`] builds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Dir,
}

/// How deep a walk goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkDepth {
    Shallow,
    Recursive,
}

/// Whether the marker walk stops below a matched directory.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prune {
    StopBelowMatch,
    KeepWalking,
}

pub(crate) fn register(
    lua: &Lua,
    datamile: &Table,
    helpers: &Table,
    empty_dict_mt: &Table,
) -> mlua::Result<()> {
    let fs_table = lua.create_table()?;
    let natives = lua.create_table()?;

    natives.set(
        "expand_path",
        lua.create_function(|_, raw: String| {
            Ok(crate::expand_path(&raw).to_string_lossy().into_owned())
        })?,
    )?;
    natives.set(
        "resolve",
        lua.create_function(|lua, (raw, base): (String, Option<String>)| {
            let base = match base {
                Some(base) => PathBuf::from(base),
                None => crate::working_dir(lua)?,
            };

            let resolved = crate::path_rule::resolve_or_base(Path::new(&raw), &base);

            Ok(resolved.to_string_lossy().into_owned())
        })?,
    )?;
    natives.set(
        "is_blank",
        lua.create_function(|_, raw: String| Ok(crate::path_rule::is_blank(&raw)))?,
    )?;
    natives.set(
        "files",
        lua.create_function(
            |lua, (dir, recursive, extensions): (String, bool, Vec<String>)| {
                let depth = if recursive {
                    WalkDepth::Recursive
                } else {
                    WalkDepth::Shallow
                };

                files(lua, &dir, depth, &extensions)
            },
        )?,
    )?;
    natives.set(
        "dirs",
        lua.create_function(|lua, (dir, recursive): (String, bool)| {
            let depth = if recursive {
                WalkDepth::Recursive
            } else {
                WalkDepth::Shallow
            };

            dirs(lua, &dir, depth)
        })?,
    )?;
    natives.set(
        "roots",
        lua.create_function(
            |lua, (dir, markers, prune): (String, Vec<String>, bool)| {
                let prune = if prune {
                    Prune::StopBelowMatch
                } else {
                    Prune::KeepWalking
                };

                roots(lua, &dir, &markers, prune)
            },
        )?,
    )?;

    lua.load(LUA_FS)
        .call::<()>((fs_table.clone(), helpers.clone(), natives))?;

    fs_table.set("exists", lua.create_function(exists)?)?;
    fs_table.set("read", lua.create_function(read)?)?;
    fs_table.set("read_lines", lua.create_function(read_lines)?)?;
    fs_table.set("read_dotenv", lua.create_function(read_dotenv)?)?;
    fs_table.set(
        "read_json",
        object_reader(lua, ObjectFormat::Json, empty_dict_mt)?,
    )?;
    fs_table.set(
        "read_toml",
        object_reader(lua, ObjectFormat::Toml, empty_dict_mt)?,
    )?;

    datamile.set("fs", fs_table)
}

/// Resolves one path argument through the `d.fs` path rule and runs the read
/// hook with the resolved absolute path.
///
/// An absent or blank path skips the path steps and returns `None`.
fn resolved_path(lua: &Lua, raw: Option<String>) -> mlua::Result<Option<PathBuf>> {
    let Some(raw) = raw else {
        return Ok(None);
    };

    let Some(path) = crate::resolve_argument(lua, Path::new(&raw))? else {
        return Ok(None);
    };

    crate::notify_read(lua, &path)?;

    Ok(Some(path))
}

fn exists(lua: &Lua, raw: Option<String>) -> mlua::Result<bool> {
    let Some(path) = resolved_path(lua, raw)? else {
        return Ok(false);
    };

    Ok(path.exists())
}

fn read(lua: &Lua, raw: Option<String>) -> mlua::Result<Option<String>> {
    let Some(path) = resolved_path(lua, raw)? else {
        return Ok(None);
    };

    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(mlua::Error::external(err)),
    }
}

/// Reads a file as a clean 1-based array of trimmed, non-empty, non-comment
/// lines. A missing file is an empty array.
fn read_lines(lua: &Lua, raw: Option<String>) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let Some(path) = resolved_path(lua, raw)? else {
        return Ok(table);
    };

    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(table),
        Err(err) => return Err(mlua::Error::external(err)),
    };

    let mut index = 0;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        index += 1;
        table.raw_set(index, trimmed)?;
    }

    Ok(table)
}

fn read_dotenv(lua: &Lua, raw: Option<String>) -> mlua::Result<Option<Table>> {
    let Some(path) = resolved_path(lua, raw)? else {
        return Ok(None);
    };

    let loader = dotenv_ng_core::EnvLoader::with_path(&path)
        .sequence(dotenv_ng_core::EnvSequence::InputOnly)
        .required(true);

    match loader.load() {
        Ok(vars) => {
            let table = lua.create_table()?;

            for (key, value) in vars {
                table.set(key, value)?;
            }

            Ok(Some(table))
        }
        Err(err) if err.not_found() => Ok(None),
        Err(err) => Err(mlua::Error::external(err)),
    }
}

/// Builds one `d.fs.read_json`/`read_toml` function.
fn object_reader(
    lua: &Lua,
    format: ObjectFormat,
    empty_dict_mt: &Table,
) -> mlua::Result<Function> {
    let empty_dict_mt = empty_dict_mt.clone();

    lua.create_function(move |lua: &Lua, raw: Option<String>| {
        read_object(lua, format, raw, &empty_dict_mt)
    })
}

/// Reads an object through the memo and the host hooks.
///
/// A missing file is `nil`. A parse error is loud.
fn read_object(
    lua: &Lua,
    format: ObjectFormat,
    raw: Option<String>,
    empty_dict_mt: &Table,
) -> mlua::Result<Value> {
    let Some(raw) = raw else {
        return Ok(Value::Nil);
    };

    crate::read_memoized_with(
        lua,
        object_kind(format),
        Path::new(&raw),
        |resolved| parse_object(lua, format, resolved),
        |lua, tree| serde_lua::to_lua(lua, tree, empty_dict_mt),
    )
}

/// The memo key that keeps the JSON and TOML readers apart.
const fn object_kind(format: ObjectFormat) -> &'static str {
    match format {
        ObjectFormat::Json => "json",
        ObjectFormat::Toml => "toml",
    }
}

/// Parses the object, preferring the host cache over disk.
///
/// A missing path is `nil`; an existing path that cannot be canonicalized or
/// read makes the read fail loudly.
fn parse_object(
    lua: &Lua,
    format: ObjectFormat,
    resolved: &Path,
) -> AnyResult<serde_lua::Value> {
    let canonical = match datamile_fs::canonical_existing(resolved) {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_lua::Value::Null);
        }
        Err(error) => return Err(error.into()),
    };

    if let Some(read_object) = crate::copy_hooks::<FsHooks>(lua).read_object {
        let json = read_object(lua, format, &canonical)?;

        return serde_lua::from_json_value(json);
    }

    let text = std::fs::read_to_string(&canonical).map_err(|error| {
        anyhow::Error::new(error)
            .context(format!("failed to read {}", canonical.display()))
    })?;

    match format {
        ObjectFormat::Json => serde_lua::from_json(&text),
        ObjectFormat::Toml => serde_lua::from_toml(&text),
    }
}

/// Whether the host lets a directory entry be seen.
fn allowed(lua: &Lua, path: &Path) -> bool {
    match crate::copy_hooks::<FsHooks>(lua).allow_entry {
        Some(allow_entry) => allow_entry(lua, path),
        None => true,
    }
}

fn walk_builder(root: &Path, depth: WalkDepth) -> WalkDir {
    let builder = WalkDir::new(root).follow_links(true);

    match depth {
        WalkDepth::Recursive => builder,
        WalkDepth::Shallow => builder.max_depth(1),
    }
}

/// Walks `root`, hiding any entry the host refuses and its whole subtree.
fn walk<'a>(
    lua: &'a Lua,
    root: &Path,
    depth: WalkDepth,
) -> impl Iterator<Item = walkdir::Result<DirEntry>> + 'a {
    walk_builder(root, depth)
        .into_iter()
        .filter_entry(move |entry| allowed(lua, entry.path()))
}

fn matches_ext(path: &Path, extensions: &[String]) -> bool {
    if extensions.is_empty() {
        return true;
    }

    let Some(ext) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };

    extensions
        .iter()
        .any(|wanted| wanted.eq_ignore_ascii_case(ext))
}

fn entry_with_metadata(entry: &DirEntry) -> mlua::Result<(PathBuf, Metadata)> {
    let meta = entry.metadata().map_err(mlua::Error::external)?;

    Ok((entry.path().to_path_buf(), meta))
}

/// Whether one walked entry belongs in the result for `kind`.
fn keeps(entry: &DirEntry, root: &Path, kind: EntryKind, extensions: &[String]) -> bool {
    match kind {
        EntryKind::File => {
            entry.file_type().is_file() && matches_ext(entry.path(), extensions)
        }
        EntryKind::Dir => entry.file_type().is_dir() && entry.path() != root,
    }
}

/// Collects the entries of one kind, naturally sorted, with their stat data.
fn collect_entries(
    lua: &Lua,
    root: &Path,
    depth: WalkDepth,
    kind: EntryKind,
    extensions: &[String],
) -> mlua::Result<Vec<(PathBuf, Metadata)>> {
    let mut entries = Vec::new();

    for entry in walk(lua, root, depth) {
        let entry = entry.map_err(mlua::Error::external)?;
        if !keeps(&entry, root, kind, extensions) {
            continue;
        }

        entries.push(entry_with_metadata(&entry)?);
    }

    entries.sort_by(|(left, _), (right, _)| alphanumeric_sort::compare_path(left, right));

    Ok(entries)
}

/// Lists file entries with their stat data in one walk.
fn files(
    lua: &Lua,
    dir: &str,
    depth: WalkDepth,
    extensions: &[String],
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let Some(root) = crate::resolve_argument(lua, Path::new(dir))? else {
        return Ok(table);
    };

    if !root.is_dir() {
        return Ok(table);
    }

    let entries = collect_entries(lua, &root, depth, EntryKind::File, extensions)?;
    set_entry_tables(lua, &table, &entries, EntryKind::File)?;

    Ok(table)
}

/// Lists subdirectory entries with their mtime in one walk.
fn dirs(lua: &Lua, dir: &str, depth: WalkDepth) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let Some(root) = crate::resolve_argument(lua, Path::new(dir))? else {
        return Ok(table);
    };

    if !root.is_dir() {
        return Ok(table);
    }

    let entries = collect_entries(lua, &root, depth, EntryKind::Dir, &[])?;
    set_entry_tables(lua, &table, &entries, EntryKind::Dir)?;

    Ok(table)
}

fn set_entry_tables(
    lua: &Lua,
    table: &Table,
    entries: &[(PathBuf, Metadata)],
    kind: EntryKind,
) -> mlua::Result<()> {
    for (index, (path, meta)) in entries.iter().enumerate() {
        table.raw_set(index + 1, entry_table(lua, path, meta, kind)?)?;
    }

    Ok(())
}

/// Finds directories holding any marker, canonicalized and naturally sorted.
fn roots(lua: &Lua, dir: &str, markers: &[String], prune: Prune) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let Some(root) = crate::resolve_argument(lua, Path::new(dir))? else {
        return Ok(table);
    };

    if !root.is_dir() {
        return Ok(table);
    }

    let found = match prune {
        Prune::StopBelowMatch => roots_pruned(lua, &root, markers)?,
        Prune::KeepWalking => roots_by_marker(lua, &root, markers)?,
    };

    let mut found: Vec<PathBuf> = found
        .into_iter()
        .map(|path| crate::canonical_path(&path))
        .collect();

    found.sort_by(|left, right| alphanumeric_sort::compare_path(left, right));
    found.dedup();

    for (index, path) in found.iter().enumerate() {
        table.raw_set(index + 1, path.to_string_lossy().into_owned())?;
    }

    Ok(table)
}

/// Collects every directory whose entries name a marker, with no extra `stat`
/// per directory. The walk already read each entry name.
fn roots_by_marker(
    lua: &Lua,
    root: &Path,
    markers: &[String],
) -> mlua::Result<Vec<PathBuf>> {
    let mut owners = HashSet::new();

    for entry in walk(lua, root, WalkDepth::Recursive) {
        let entry = entry.map_err(mlua::Error::external)?;
        if let Some(owner) = marker_owner(root, entry.path(), markers) {
            owners.insert(owner);
        }
    }

    Ok(owners.into_iter().collect())
}

/// Returns the directory inside `root` that holds `path` under one of
/// `markers`, if any.
fn marker_owner(root: &Path, path: &Path, markers: &[String]) -> Option<PathBuf> {
    for marker in markers {
        let marker = Path::new(marker);
        if !path.ends_with(marker) {
            continue;
        }

        let Some(owner) = path.ancestors().nth(marker.components().count()) else {
            continue;
        };

        if !owner.starts_with(root) {
            continue;
        }

        return Some(owner.to_path_buf());
    }

    None
}

/// Collects matched directories and stops below each one, using one `stat` per
/// directory.
fn roots_pruned(
    lua: &Lua,
    root: &Path,
    markers: &[String],
) -> mlua::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut walker = walk_builder(root, WalkDepth::Recursive).into_iter();

    while let Some(entry) = walker.next() {
        let entry = entry.map_err(mlua::Error::external)?;
        if !entry.file_type().is_dir() {
            continue;
        }

        if !allowed(lua, entry.path()) {
            walker.skip_current_dir();
            continue;
        }

        if !markers
            .iter()
            .any(|marker| entry.path().join(marker).exists())
        {
            continue;
        }

        found.push(entry.path().to_path_buf());
        walker.skip_current_dir();
    }

    Ok(found)
}

/// Builds one entry table from its stat data.
fn entry_table(
    lua: &Lua,
    path: &Path,
    meta: &Metadata,
    kind: EntryKind,
) -> mlua::Result<Table> {
    let entry = lua.create_table()?;

    entry.set("path", path.to_string_lossy().into_owned())?;
    entry.set("name", lossy(path.file_name()))?;
    entry.set("mtime", mtime_seconds(meta))?;

    if kind == EntryKind::File {
        entry.set("stem", lossy(path.file_stem()))?;
        entry.set("ext", lossy(path.extension()))?;
        entry.set("byte_size", meta.len())?;
    }

    Ok(entry)
}

/// Renders one path part as a Lua string, or `""` when it is absent.
fn lossy(part: Option<&OsStr>) -> String {
    let Some(part) = part else {
        return String::new();
    };

    part.to_string_lossy().into_owned()
}

/// Modification time in whole seconds since the Unix epoch. `0` means the
/// platform did not report one; the field is informational.
fn mtime_seconds(meta: &Metadata) -> u64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };

    let Ok(elapsed) = modified.duration_since(std::time::SystemTime::UNIX_EPOCH) else {
        return 0;
    };

    elapsed.as_secs()
}
