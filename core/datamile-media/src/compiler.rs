use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use alphanumeric_sort::compare_str;
use anyhow::{Context, Result, bail};
use datamile_cache::FileStat;
use datamile_cache::stat::LOCK_SUFFIX;
use datamile_fs::SelfWrites;
use datamile_images::{
    FilterType, FitMode, ImageError, ImageSpec, MAX_IMAGE_DIMENSION, parse_filter,
    parse_fit_mode, render_master_cached,
};
use datamile_lua_domain::DomainLuaEngine;
use datamile_lua_domain::sort::lua_to_sort_key;
use serde_json::{Value, json};

/// One compiled root, ready to write and ingest.
#[derive(Debug, Clone)]
pub struct CompiledRoot {
    pub media_type: String,
    pub dir: PathBuf,
    pub id: String,
    pub lock_json: String,
    pub dependencies: Vec<PathBuf>,
    pub modified: bool,
    /// Stat of the lock on disk after writing or verifying it. This is what the
    /// next pass compares against to notice a deleted or hand-edited lock.
    pub lock_stat: FileStat,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    Write,
    Preview,
}

/// Reserved Lua field carrying one node's opt-in sort key. Rust strips it
/// before the tree turns into JSON, so it never reaches the lock.
const SORT_SIDECAR: &str = "__datamile_sort";

/// Tie-break for nodes that share a sort key. A physical node carries a
/// location, so its path orders it naturally; a virtual node has none and
/// falls back to the order `select` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LocationTie {
    Physical(String),
    Virtual,
}

impl Ord for LocationTie {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Physical(a), Self::Physical(b)) => compare_str(a, b),
            (Self::Physical(_), Self::Virtual) => Ordering::Less,
            (Self::Virtual, Self::Physical(_)) => Ordering::Greater,
            (Self::Virtual, Self::Virtual) => Ordering::Equal,
        }
    }
}

impl PartialOrd for LocationTie {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn location_tie(item: &mlua::Table) -> mlua::Result<LocationTie> {
    let Some(location) = item.get::<Option<mlua::Table>>("location")? else {
        return Ok(LocationTie::Virtual);
    };
    let path = location.get::<Option<String>>("path")?;

    Ok(path.map_or(LocationTie::Virtual, LocationTie::Physical))
}

/// Sorts every `nodes.<name>` list that declared `sort`, at every level of the
/// tree, and strips the sidecar so it never reaches the lock. Children are
/// sorted first, so a parent list never moves a child before it is ready.
fn apply_node_sorts(entity: &mlua::Table) -> mlua::Result<()> {
    let Some(nodes) = entity.get::<Option<mlua::Table>>("nodes")? else {
        return Ok(());
    };

    for pair in nodes.pairs::<String, mlua::Table>() {
        let (name, items) = pair?;

        for item in items.sequence_values::<mlua::Table>() {
            apply_node_sorts(&item?)?;
        }

        sort_node_list(&name, &items)?;
    }

    Ok(())
}

/// Sorts by `(SortKey, LocationTie, select_index)`, a strict total order.
fn sort_node_list(name: &str, items: &mlua::Table) -> mlua::Result<()> {
    let owner = format!("media.node '{name}'");
    let mut entries = Vec::new();

    for (index, item) in items.sequence_values::<mlua::Table>().enumerate() {
        let item = item?;
        // No sidecar means the node declared no `sort`; keep `select` order.
        let Some(sidecar) = item.get::<Option<mlua::Table>>(SORT_SIDECAR)? else {
            return Ok(());
        };

        let raw: mlua::Value = sidecar.get("key")?;
        entries.push((
            lua_to_sort_key(&raw, &owner).map_err(mlua::Error::external)?,
            location_tie(&item)?,
            index,
            item,
        ));
    }

    // Unstable sort: the index is the final term, so the comparator is a strict
    // total order and no entry can swap places on equal keys.
    entries.sort_unstable_by(|(a_key, a_tie, a_index, _), (b_key, b_tie, b_index, _)| {
        a_key
            .cmp(b_key)
            .then_with(|| a_tie.cmp(b_tie))
            .then_with(|| a_index.cmp(b_index))
    });

    for (offset, (_, _, _, item)) in entries.iter().enumerate() {
        item.raw_set(SORT_SIDECAR, mlua::Value::Nil)?;
        items.raw_set(offset + 1, item)?;
    }

    Ok(())
}

/// Compiles one root directory in a single Lua pass.
pub fn compile_root(
    engine: &DomainLuaEngine,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
    active_writes: Option<&SelfWrites>,
) -> Result<CompiledRoot> {
    compile_root_impl(
        engine,
        media_type,
        root_dir,
        cache_root,
        active_writes,
        WriteMode::Write,
    )
}

/// Renders a root without touching its lock file, for `compile --stdout`.
pub fn preview_root(
    engine: &DomainLuaEngine,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
) -> Result<String> {
    Ok(compile_root_impl(
        engine,
        media_type,
        root_dir,
        cache_root,
        None,
        WriteMode::Preview,
    )?
    .lock_json)
}

fn compile_root_impl(
    engine: &DomainLuaEngine,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
    active_writes: Option<&SelfWrites>,
    mode: WriteMode,
) -> Result<CompiledRoot> {
    let root_canon = root_dir
        .canonicalize()
        .unwrap_or_else(|_| root_dir.to_path_buf());

    engine.runtime.clear_entity_memo();
    let _ = engine.runtime.take_dependencies();
    engine.runtime.reset_globals()?;

    // Held until this function returns, `?` included: a lock is never an input.
    let _compile_guard = engine.runtime.compile_guard()?;

    let compile_fn: mlua::Function = engine
        .runtime
        .lua
        .globals()
        .get("__DATAMILE_COMPILE_ROOT")
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let lua_value: mlua::Value = compile_fn
        .call((media_type, root_canon.to_string_lossy()))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if let mlua::Value::Table(root) = &lua_value {
        apply_node_sorts(root).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let mut value: Value = engine
        .runtime
        .from_value(lua_value)
        .context("Compiled root is not representable as JSON")?;

    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .context("Compiled root has no id")?
        .to_string();

    let mut external_deps: Vec<PathBuf> = engine
        .runtime
        .take_dependencies()
        .into_iter()
        .filter(|dep| !dep.starts_with(&root_canon))
        .collect();
    external_deps.sort();

    if let Some(images) = value.get_mut("images") {
        process_images(&root_canon, cache_root, images, &mut external_deps)?;
    }

    strip_empty_values(&mut value);
    sort_json_keys(&mut value);

    let mut lock_value = json!({ media_type: value });
    strip_empty_values(&mut lock_value);
    sort_json_keys(&mut lock_value);

    let lock_json = serde_json::to_string_pretty(&lock_value)?;
    let lock_path = root_canon.join(format!("{media_type}{LOCK_SUFFIX}"));
    let modified =
        std::fs::read_to_string(&lock_path).map_or(true, |old| old != lock_json);

    if modified && mode == WriteMode::Write {
        write_lock(&lock_path, &lock_json, active_writes)?;
    }

    // A preview is never recorded, so only a written lock has a stat to report.
    let lock_stat = match mode {
        WriteMode::Write => FileStat::from(&std::fs::metadata(&lock_path)?),
        WriteMode::Preview => FileStat::default(),
    };

    engine.runtime.clear_entity_memo();

    Ok(CompiledRoot {
        media_type: media_type.to_string(),
        dir: root_canon,
        id,
        lock_json,
        dependencies: external_deps,
        modified,
        lock_stat,
    })
}

/// A read-only filesystem is a per-entity failure, not a permission bug worth
/// reporting as a crash: the caller isolates the entity and keeps its entry.
fn is_read_only(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
    )
}

/// Writes the lock. A declared write records both paths it touches, so the
/// watcher ignores the `inotify` events the write causes.
fn write_lock(
    lock_path: &Path,
    lock_json: &str,
    active_writes: Option<&SelfWrites>,
) -> Result<()> {
    let written = active_writes.map_or_else(
        || datamile_fs::write_atomic(lock_path, lock_json),
        |writes| datamile_fs::write_atomic_declared(lock_path, lock_json, writes),
    );

    match written {
        Ok(()) => {}
        Err(error) if is_read_only(&error) => bail!(
            "{} could not be updated; datamile cannot recompile on a read-only path",
            lock_path.display()
        ),
        Err(error) => return Err(error.into()),
    }

    Ok(())
}

fn parse_fit(
    fields: &serde_json::Map<String, Value>,
    namespace: &str,
) -> Result<(FitMode, u32, u32)> {
    let fit = fields
        .get("fit")
        .and_then(Value::as_array)
        .context(format!(
            "image '{namespace}': 'fit' must be a [mode, w, h] tuple"
        ))?;
    if fit.len() != 3 {
        bail!("image '{namespace}': 'fit' must contain exactly 3 elements");
    }

    let mode = fit[0]
        .as_str()
        .and_then(parse_fit_mode)
        .context(format!("image '{namespace}': unknown fit mode"))?;

    let dimension = |value: &Value, axis: &str| -> Result<u32> {
        value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (1..=MAX_IMAGE_DIMENSION).contains(n))
            .context(format!("image '{namespace}': invalid {axis} dimension"))
    };

    Ok((
        mode,
        dimension(&fit[1], "width")?,
        dimension(&fit[2], "height")?,
    ))
}

fn parse_sources(sources: Option<&Value>, namespace: &str) -> Result<Vec<String>> {
    let invalid = || {
        anyhow::anyhow!(
            "image '{namespace}': 'sources' must be a string or list of strings"
        )
    };

    match sources {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(path)) if path.is_empty() => Ok(Vec::new()),
        Some(Value::String(path)) => Ok(vec![path.clone()]),
        // Lua `{}` (and `{ nil }`) reaches serde as an empty object.
        Some(Value::Object(map)) if map.is_empty() => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut sources = Vec::with_capacity(items.len());
            for item in items {
                let path = item.as_str().ok_or_else(invalid)?;
                if !path.is_empty() {
                    sources.push(path.to_string());
                }
            }
            Ok(sources)
        }
        Some(_) => Err(invalid()),
    }
}

/// `edit` is a presence switch: absent copies the source, present resizes it.
fn parse_edit(edit: Option<&Value>, namespace: &str) -> Result<Option<ImageSpec>> {
    let Some(edit) = edit.filter(|value| !value.is_null()) else {
        return Ok(None);
    };

    let is_empty = edit.as_array().is_some_and(Vec::is_empty)
        || edit.as_object().is_some_and(serde_json::Map::is_empty);
    if is_empty {
        bail!("image '{namespace}': 'edit' must not be empty");
    }

    let Some(fields) = edit.as_object() else {
        bail!("image '{namespace}': 'edit' must be a table");
    };

    for key in fields.keys() {
        if key != "fit" && key != "filter" {
            bail!("image '{namespace}': unknown key '{key}' in 'edit'");
        }
    }

    let (fit_mode, target_width, target_height) = parse_fit(fields, namespace)?;
    let filter_type = match fields.get("filter") {
        None => FilterType::CatmullRom,
        Some(value) => value
            .as_str()
            .and_then(parse_filter)
            .context(format!("image '{namespace}': missing or unknown filter"))?,
    };

    Ok(Some(ImageSpec {
        fit_mode,
        target_width,
        target_height,
        filter_type,
    }))
}

struct ParsedImage {
    edit: Option<ImageSpec>,
    sources: Vec<String>,
}

/// The top-level image table holds only `edit` and `sources`; a moved
/// `fit`/`filter` gets its own message so the fix is obvious.
fn parse_image_spec(spec: &Value, namespace: &str) -> Result<ParsedImage> {
    let Some(fields) = spec.as_object() else {
        bail!("image '{namespace}': expected table");
    };

    for key in fields.keys() {
        match key.as_str() {
            "edit" | "sources" => {}
            "fit" | "filter" => bail!(
                "image '{namespace}': top-level '{key}' must be moved inside 'edit'"
            ),
            other => bail!("image '{namespace}': unknown key '{other}'"),
        }
    }

    // `edit` is validated before `sources`, so a broken edit fails even when
    // the source list is `nil`.
    let edit = parse_edit(fields.get("edit"), namespace)?;
    let sources = parse_sources(fields.get("sources"), namespace)?;

    Ok(ParsedImage { edit, sources })
}

fn render_entries(
    root: &Path,
    cache_root: &Path,
    namespace: &str,
    parsed: &ParsedImage,
    deps: &mut Vec<PathBuf>,
) -> Result<Vec<Value>> {
    let mut entries = Vec::new();
    for raw in &parsed.sources {
        let target = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            root.join(raw)
        };
        let Ok(canonical) = target.canonicalize() else {
            continue;
        };
        if !canonical.is_file() {
            continue;
        }

        let master =
            match render_master_cached(&canonical, parsed.edit.as_ref(), cache_root) {
                Ok(master) => master,
                Err(ImageError::Decode { .. } | ImageError::SourceRead { .. }) => {
                    continue;
                }
                Err(error) => {
                    log::error!("image '{namespace}' ({}): {error}", canonical.display());
                    return Err(error).with_context(|| {
                        format!("image '{namespace}' ({})", canonical.display())
                    });
                }
            };

        let path_for_json = canonical.strip_prefix(root).map_or_else(
            |_| canonical.to_string_lossy().to_string(),
            |rel| rel.to_string_lossy().to_string(),
        );
        if !canonical.starts_with(root) && !deps.contains(&canonical) {
            deps.push(canonical);
        }

        entries.push(json!({
            "address": master.address,
            "width": master.rendered_width,
            "height": master.rendered_height,
            "edit": master.edit.as_ref().map(|edit| json!({
                "fit": edit.fit,
                "filter": edit.filter,
            })),
            "source": {
                "file": {
                    "path": path_for_json,
                    "mtime": master.source_mtime,
                    "byte_size": master.source_byte_size
                }
            }
        }));
    }

    Ok(entries)
}

fn process_images(
    root: &Path,
    cache_root: &Path,
    images: &mut Value,
    deps: &mut Vec<PathBuf>,
) -> Result<()> {
    let Some(namespaces) = images.as_object_mut() else {
        return Ok(());
    };

    for (namespace, spec) in namespaces.iter_mut() {
        // A list of specs is compiled one by one; a single spec is a list of
        // one. Any other shape is rejected by `parse_image_spec`.
        let specs: Vec<Value> = match spec {
            Value::Array(items) => items.clone(),
            _ => vec![spec.clone()],
        };

        let mut entries = Vec::new();
        for one in &specs {
            let parsed = parse_image_spec(one, namespace)?;
            entries.extend(render_entries(root, cache_root, namespace, &parsed, deps)?);
        }
        *spec = Value::Array(entries);
    }

    Ok(())
}

/// Drops empty strings, nulls, empty objects and empty arrays.
pub fn strip_empty_values(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for v in map.values_mut() {
                strip_empty_values(v);
            }
            map.retain(|_, v| match v {
                Value::String(s) => !s.is_empty(),
                Value::Null => false,
                Value::Object(m) => !m.is_empty(),
                Value::Array(a) => !a.is_empty(),
                _ => true,
            });
        }
        Value::Array(items) => {
            for v in items.iter_mut() {
                strip_empty_values(v);
            }
            items.retain(|v| match v {
                Value::String(s) => !s.is_empty(),
                Value::Null => false,
                Value::Object(m) => !m.is_empty(),
                Value::Array(a) => !a.is_empty(),
                _ => true,
            });
        }
        _ => {}
    }
}

/// Root and node primitives, in the order a reader of a lock file expects.
const PRIMITIVE_KEYS: [&str; 6] =
    ["id", "location", "tags", "objects", "images", "nodes"];

/// Primitives rank first, every other key ranks last and sorts alphabetically.
fn key_rank(key: &str) -> usize {
    PRIMITIVE_KEYS
        .iter()
        .position(|primitive| *primitive == key)
        .unwrap_or(PRIMITIVE_KEYS.len())
}

/// Deterministic key order so lock bytes are stable across runs.
pub fn sort_json_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> =
                std::mem::take(map).into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| {
                key_rank(a).cmp(&key_rank(b)).then_with(|| a.cmp(b))
            });
            for (key, mut v) in entries {
                sort_json_keys(&mut v);
                map.insert(key, v);
            }
        }
        Value::Array(items) => {
            for v in items {
                sort_json_keys(v);
            }
        }
        _ => {}
    }
}
