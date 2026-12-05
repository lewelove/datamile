use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Result;
use datamile_images::ImageError;
use datamile_lua_stdlib::read_memoized;
use mlua::{Lua, Table, Value};
use serde::Serialize;

use crate::lua_state::{engine_cache_root, record_dependency};
use crate::lua_vm::MediaVm;

/// The image header `d.fs.read_image` hands to Lua.
#[derive(Serialize)]
struct ImageInfo {
    width: u32,
    height: u32,
    format: String,
}

/// Registers the native helpers `media.lua` and `compile_root.lua` call, plus
/// the audio and image readers injected into `d.fs`.
pub(crate) fn register_native_helpers(engine: &MediaVm) -> Result<()> {
    let lua = &engine.lua;
    let lua_err = |e: mlua::Error| anyhow::anyhow!("{e}");

    let dir_fn = lua
        .create_function(|lua, root: String| dir_location(lua, &root))
        .map_err(lua_err)?;
    lua.globals()
        .set("__DATAMILE_DIR_LOCATION", dir_fn)
        .map_err(lua_err)?;

    let node_fn = lua
        .create_function(|lua, (root, raw): (String, String)| {
            node_location(lua, &root, &raw)
        })
        .map_err(lua_err)?;
    lua.globals()
        .set("__DATAMILE_NODE_LOCATION", node_fn)
        .map_err(lua_err)?;

    let fs_table: Table = lua
        .globals()
        .get::<Table>("datamile")
        .and_then(|datamile| datamile.get::<Table>("fs"))
        .map_err(lua_err)?;

    fs_table
        .set("read_audio", audio_reader(lua).map_err(lua_err)?)
        .map_err(lua_err)?;
    fs_table
        .set("read_image", image_reader(lua).map_err(lua_err)?)
        .map_err(lua_err)?;

    Ok(())
}

/// Builds `d.fs.read_audio`, which reads tag and stream data through the memo.
fn audio_reader(lua: &Lua) -> mlua::Result<mlua::Function> {
    lua.create_function(|lua, raw: Option<String>| {
        let Some(path) = raw else {
            return Ok(Value::Nil);
        };
        let cache_root = engine_cache_root(lua)?;

        read_memoized(lua, "audio", Path::new(&path), |probe_path| {
            crate::audio::probe_file_cached_canonical(probe_path, &cache_root)
        })
    })
}

/// Builds `d.fs.read_image`, which reads an image header through the memo.
fn image_reader(lua: &Lua) -> mlua::Result<mlua::Function> {
    lua.create_function(|lua, raw: Option<String>| {
        let Some(path) = raw else {
            return Ok(Value::Nil);
        };
        if path.trim().is_empty() {
            return Ok(Value::Nil);
        }
        let cache_root = engine_cache_root(lua)?;

        read_memoized(lua, "image", Path::new(&path), |probe_path| {
            probe_image(probe_path, &cache_root)
        })
    })
}

/// Reads one image header, or `None` when the path holds no readable image.
///
/// A missing file, a directory and a file that does not decode are ordinary
/// "no image here" answers, so a hook can test for one without failing the
/// whole compile.
fn probe_image(path: &Path, cache_root: &Path) -> Result<Option<ImageInfo>> {
    if !path.is_file() {
        return Ok(None);
    }

    match datamile_images::probe_image_cached_canonical(path, cache_root) {
        Ok(probe) => Ok(Some(ImageInfo {
            width: probe.width,
            height: probe.height,
            format: probe.format,
        })),
        Err(ImageError::Decode { .. } | ImageError::SourceRead { .. }) => Ok(None),
        Err(ImageError::Io(source)) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn resolve_target(root: &Path, raw: &str) -> PathBuf {
    let expanded = datamile_fs::expand_path(raw);
    if expanded.is_absolute() {
        expanded
    } else {
        root.join(expanded)
    }
}

fn mtime_seconds(meta: &std::fs::Metadata) -> u64 {
    datamile_fs::file_meta(meta).map_or(0, |m| m.mtime)
}

fn dir_location(lua: &Lua, root: &str) -> mlua::Result<Value> {
    // No mtime or byte_size: writing `<type>.lock.json` bumps the directory's
    // mtime, so any value here would make every recompile produce new lock
    // bytes. Only files carry stats, and only where a cache keys on them.
    let location = lua.create_table()?;
    location.set("kind", "dir")?;
    location.set("path", root)?;
    Ok(Value::Table(location))
}

/// Resolves one `select` result and returns `{ path, location }`, or `nil` when
/// the target no longer exists.
fn node_location(lua: &Lua, root: &str, raw: &str) -> mlua::Result<Value> {
    let root_path = datamile_fs::expand_path(root);
    let root_canon = root_path
        .canonicalize()
        .unwrap_or_else(|_| root_path.clone());
    let target = resolve_target(&root_path, raw);

    let Ok(canonical) = target.canonicalize() else {
        return Ok(Value::Nil);
    };
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return Ok(Value::Nil);
    };

    let kind = if meta.is_dir() { "dir" } else { "file" };
    let location_path = if let Ok(rel) = canonical.strip_prefix(&root_canon) {
        rel.to_string_lossy().to_string()
    } else {
        // A target outside the media root is a hot-reload dependency: the
        // watcher has to see it change even though no root contains it.
        record_dependency(lua, &canonical)?;
        canonical.to_string_lossy().to_string()
    };

    let location = lua.create_table()?;
    location.set("kind", kind)?;
    location.set("path", location_path)?;
    if kind == "file" {
        location.set("mtime", mtime_seconds(&meta))?;
        location.set("byte_size", meta.len())?;
    }

    let result = lua.create_table()?;
    result.set("path", canonical.to_string_lossy().to_string())?;
    result.set("location", location)?;
    Ok(Value::Table(result))
}
