use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::Result;
use datamile_images::ImageError;
use datamile_stdlib::read_memoized;
use mlua::{Lua, LuaSerdeExt, Table, Value};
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

    lua.globals()
        .set("__DATAMILE_ARRAY_MT", lua.array_metatable())?;

    let dir_fn = lua.create_function(|lua, root: String| dir_location(lua, &root))?;
    lua.globals().set("__DATAMILE_DIR_LOCATION", dir_fn)?;

    let node_fn =
        lua.create_function(|lua, (root, raw, node_name): (String, String, String)| {
            node_location(lua, &root, &raw, &node_name)
        })?;
    lua.globals().set("__DATAMILE_NODE_LOCATION", node_fn)?;

    install_pairs_metamethod(lua)?;

    let check_tag_fn = lua.create_function(
        |lua, (owner, name, value): (String, String, mlua::Value)| {
            check_tag_value(lua, &owner, &name, &value)
        },
    )?;
    lua.globals().set("__DATAMILE_CHECK_TAG", check_tag_fn)?;

    let check_info_name_fn =
        lua.create_function(|_, (owner, name): (String, String)| {
            check_info_name(&owner, &name)
        })?;
    lua.globals()
        .set("__DATAMILE_CHECK_INFO_NAME", check_info_name_fn)?;

    let check_info_fn = lua.create_function(
        |lua, (owner, name, value): (String, String, mlua::Value)| {
            check_info_value(lua, &owner, &name, &value)
        },
    )?;
    lua.globals().set("__DATAMILE_CHECK_INFO", check_info_fn)?;

    let convert_object_fn = lua.create_function(
        |lua, (owner, name, value): (String, String, mlua::Value)| {
            convert_object(lua, &owner, &name, value)
        },
    )?;
    lua.globals()
        .set("__DATAMILE_CONVERT_OBJECT", convert_object_fn)?;

    let datamile: Table = lua.globals().get("datamile")?;
    let fs_table: Table = datamile.get("fs")?;

    fs_table.set("read_audio", audio_reader(lua)?)?;
    fs_table.set("read_image", image_reader(lua)?)?;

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
            crate::audio::probe_file_cached(probe_path, &cache_root)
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
    let canonical = match datamile_fs::canonical_existing(path) {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ImageError::Io(error).into()),
    };

    if !canonical.is_file() {
        return Ok(None);
    }

    match datamile_images::probe_image_cached(&canonical, cache_root) {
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

/// Teaches this `LuaJIT` build to honor `__pairs`, so `pairs` over a computed
/// field map forces the map and iterates its present values.
fn install_pairs_metamethod(lua: &Lua) -> mlua::Result<()> {
    let native_pairs: mlua::Function = lua.globals().get("pairs")?;
    let pairs_fn =
        lua.create_function(move |_, value: Value| -> mlua::Result<mlua::MultiValue> {
            if let Value::Table(table) = &value
                && let Some(metatable) = table.metatable()
                && let Value::Function(pair_fn) = metatable.get::<Value>("__pairs")?
            {
                return pair_fn.call(value);
            }

            native_pairs.call(value)
        })?;
    lua.globals().set("pairs", pairs_fn)?;

    Ok(())
}

/// Checks one tag hook value through the shared Lock Tags rule and names the
/// owner and field on failure.
fn check_tag_value(
    lua: &Lua,
    owner: &str,
    name: &str,
    value: &mlua::Value,
) -> mlua::Result<()> {
    let json: serde_json::Value = lua
        .from_value(value.clone())
        .map_err(|error| mlua::Error::runtime(format!("{owner} tags.{name}: {error}")))?;
    let non_finite = first_number_error(value, non_finite_tag_number)?.is_some();
    let reason = match datamile_lock::tag_value_error(&json) {
        Some(datamile_lock::TagValueError::Empty) if non_finite => {
            Some(datamile_lock::TagValueError::Kind)
        }
        other => other,
    };

    if let Some(reason) = reason {
        return Err(mlua::Error::runtime(format!(
            "{owner} tags.{name}: {}",
            reason.reason()
        )));
    }

    Ok(())
}

fn non_finite_tag_number(number: f64) -> Option<&'static str> {
    (!number.is_finite()).then_some("non-finite tag number")
}

/// Checks one Info name with the shared rule and names the owner on failure.
fn check_info_name(owner: &str, name: &str) -> mlua::Result<()> {
    if let Some(reason) = datamile_lock::info_name_error(name) {
        return Err(mlua::Error::runtime(format!(
            "{owner}: info name '{name}' {reason}"
        )));
    }

    Ok(())
}

/// Checks one Info hook value through the Lock Info type and names the owner
/// and field on failure.
fn check_info_value(
    lua: &Lua,
    owner: &str,
    name: &str,
    value: &mlua::Value,
) -> mlua::Result<()> {
    if let Some(reason) = first_number_error(value, datamile_lock::info_number_error)? {
        return Err(mlua::Error::runtime(format!(
            "{owner} info.{name}: {reason}"
        )));
    }

    let single = lua.create_table()?;
    single.set(name, value.clone())?;
    let _: datamile_lock::Info = lua
        .from_value(Value::Table(single))
        .map_err(|error| mlua::Error::runtime(format!("{owner} {error}")))?;

    Ok(())
}

/// Converts one object hook result through the shared value conversion and
/// names the owner and field on failure.
fn convert_object(
    lua: &Lua,
    owner: &str,
    name: &str,
    value: mlua::Value,
) -> mlua::Result<mlua::Value> {
    if let Some(reason) = first_number_error(&value, object_number_error)? {
        return Err(mlua::Error::runtime(format!(
            "{owner} objects.{name}: {reason}"
        )));
    }

    datamile_stdlib::normalize_json_value(lua, value)
        .map_err(|error| mlua::Error::runtime(format!("{owner} objects.{name}: {error}")))
}

fn object_number_error(number: f64) -> Option<&'static str> {
    if number.is_finite() {
        return None;
    }

    Some("object numbers must be finite")
}

/// Finds the first Lua number below `value` whose `check` reports a reason.
///
/// The walk skips a table already on the current path, so a cyclic value still
/// reaches the conversion step and fails with its own recursion error.
fn first_number_error(
    value: &mlua::Value,
    check: fn(f64) -> Option<&'static str>,
) -> mlua::Result<Option<&'static str>> {
    let mut visiting = BTreeSet::new();

    first_number_error_inner(value, check, &mut visiting)
}

fn first_number_error_inner(
    value: &mlua::Value,
    check: fn(f64) -> Option<&'static str>,
    visiting: &mut BTreeSet<*const std::ffi::c_void>,
) -> mlua::Result<Option<&'static str>> {
    match value {
        mlua::Value::Number(number) => Ok(check(*number)),
        mlua::Value::Table(table) => {
            let pointer = table.to_pointer();
            if !visiting.insert(pointer) {
                return Ok(None);
            }
            let mut reason = None;
            for pair in table.pairs::<mlua::Value, mlua::Value>() {
                let (_, child) = pair?;
                reason = first_number_error_inner(&child, check, visiting)?;
                if reason.is_some() {
                    break;
                }
            }
            visiting.remove(&pointer);
            Ok(reason)
        }
        _ => Ok(None),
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
///
/// The path must be absolute after expanding a leading tilde. A relative path
/// fails and names the Node owner, `select`, and the raw path.
fn node_location(
    lua: &Lua,
    root: &str,
    raw: &str,
    node_name: &str,
) -> mlua::Result<Value> {
    let root_path = datamile_fs::expand_path(root);
    let root_canon = root_path
        .canonicalize()
        .unwrap_or_else(|_| root_path.clone());
    let expanded = datamile_fs::expand_path(raw);
    if !expanded.is_absolute() {
        return Err(mlua::Error::runtime(format!(
            "d.node '{node_name}' select must return an absolute path: {raw}"
        )));
    }

    let Ok(canonical) = expanded.canonicalize() else {
        return Ok(Value::Nil);
    };
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return Ok(Value::Nil);
    };

    let kind = if meta.is_dir() { "dir" } else { "file" };
    if !canonical.starts_with(&root_canon) {
        // A target outside the media root is a hot-reload dependency: the
        // watcher has to see it change even though no root contains it.
        record_dependency(lua, &canonical)?;
    }
    let location_path = canonical.to_string_lossy().to_string();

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
