use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alphanumeric_sort::compare_str;
use anyhow::{Context, Result, bail};
use datamile_cache::{EntityKey, FileStat};
use datamile_fs::SelfWrites;
use datamile_images::{
    FilterType, FitMode, ImageError, ImageSpec, MAX_IMAGE_DIMENSION, parse_filter,
    parse_fit_mode, render_master_cached,
};
use datamile_lock::{
    EntityLocation, ImageEdit, ImageEntry, ImageSource, ImageSourceFile, Images,
    Location, LockFile, NodeLock, Nodes, Objects, Tags, lock_path,
};
use datamile_lua_domain::DomainLuaEngine;
use datamile_lua_domain::sort::lua_to_sort_key;
use serde::Deserialize;
use serde::de::{self, Deserializer};
use serde_json::Value;

/// One compiled root, ready to write and ingest.
#[derive(Debug, Clone)]
pub struct CompiledRoot {
    pub dir: PathBuf,
    /// The typed lock, so ingest never re-parses what the compiler just built.
    pub lock: LockFile,
    /// The same lock serialized once, for [`LockFile::write_if_changed`] and
    /// for the entity record's `raw_json`.
    pub lock_json: Arc<str>,
    pub dependencies: Vec<PathBuf>,
    pub modified: bool,
    /// Stat of the lock on disk after writing or verifying it. This is what the
    /// next pass compares against to notice a deleted or hand-edited lock.
    pub lock_stat: FileStat,
}

impl CompiledRoot {
    /// The media type this lock belongs to. The lock itself is the only owner
    /// of that value, so the two can never drift apart.
    #[must_use]
    pub fn media_type(&self) -> &str {
        &self.lock.media_type
    }

    /// The entity id, read from the lock for the same reason.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.lock.entity.id
    }

    /// The index key of this entity: its media type and dir.
    #[must_use]
    pub fn key(&self) -> EntityKey {
        EntityKey {
            media_type: self.lock.media_type.clone(),
            dir: self.dir.clone(),
        }
    }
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

/// serde turns a non-finite float into `null`, which would silently drop the
/// tag. Reject it on the Lua side before the tree crosses into JSON.
fn reject_non_finite_tags(entity: &mlua::Table) -> mlua::Result<()> {
    if let Some(tags) = entity.get::<Option<mlua::Table>>("tags")? {
        reject_non_finite_tag_table(&tags)?;
    }

    let Some(nodes) = entity.get::<Option<mlua::Table>>("nodes")? else {
        return Ok(());
    };
    for pair in nodes.pairs::<String, mlua::Table>() {
        let (_, items) = pair?;
        for item in items.sequence_values::<mlua::Table>() {
            reject_non_finite_tags(&item?)?;
        }
    }

    Ok(())
}

fn reject_non_finite_tag_table(tags: &mlua::Table) -> mlua::Result<()> {
    for pair in tags.pairs::<String, mlua::Value>() {
        let (name, value) = pair?;
        reject_non_finite_tag_value(&name, &value)?;
    }

    Ok(())
}

fn reject_non_finite_tag_value(name: &str, value: &mlua::Value) -> mlua::Result<()> {
    match value {
        mlua::Value::Number(number) if !number.is_finite() => Err(mlua::Error::external(
            anyhow::anyhow!("tag '{name}': numbers must be finite"),
        )),
        mlua::Value::Table(list) => {
            for item in list.sequence_values::<mlua::Value>() {
                reject_non_finite_tag_value(name, &item?)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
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
) -> Result<Arc<str>> {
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
    engine.runtime.clear_entity_env()?;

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
        reject_non_finite_tags(root).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let value: Value = engine
        .runtime
        .from_value(lua_value)
        .context("Compiled root is not representable as JSON")?;

    // One typed deserialization, no tree mutation: the raw image specs come out
    // typed and are rendered below into the entries the lock carries.
    let raw: RawEntity = serde_json::from_value(value)
        .map_err(|error| clean_deserialize_error(&error))
        .context("Compiled root is not a valid lock entity")?;

    if raw.id.is_empty() {
        bail!("Compiled root has no id");
    }

    let mut external_deps: Vec<PathBuf> = engine
        .runtime
        .take_dependencies()
        .into_iter()
        .filter(|dep| !dep.starts_with(&root_canon))
        .collect();
    external_deps.sort();

    let entity = raw.into_lock(&root_canon, cache_root, &mut external_deps)?;
    let lock = LockFile {
        media_type: media_type.to_string(),
        entity,
    };
    let lock_json = lock.to_json_pretty()?;
    let lock_path = lock_path(&root_canon, media_type);

    let modified = match mode {
        WriteMode::Write => lock.write_if_changed(&root_canon, active_writes)?.modified,
        WriteMode::Preview => {
            std::fs::read_to_string(&lock_path).map_or(true, |old| old != lock_json)
        }
    };

    // A preview is never recorded, so only a written lock has a stat to report.
    let lock_stat = match mode {
        WriteMode::Write => FileStat::from(&std::fs::metadata(&lock_path)?),
        WriteMode::Preview => FileStat::default(),
    };

    engine.runtime.clear_entity_memo();

    Ok(CompiledRoot {
        dir: root_canon,
        lock,
        lock_json: Arc::from(lock_json),
        dependencies: external_deps,
        modified,
        lock_stat,
    })
}

/// Drops the `at line L column C` suffix `serde_json::from_value` adds.
///
/// The positions describe a JSON tree the caller never wrote, so they point at
/// nothing a config author can fix. The message itself stays intact.
fn clean_deserialize_error(error: &serde_json::Error) -> anyhow::Error {
    let message = error.to_string();
    let without_position = message
        .rsplit_once(" at line ")
        .map_or(message.as_str(), |(head, _)| head);

    anyhow::anyhow!("{without_position}")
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
) -> Result<Vec<ImageEntry>> {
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

        entries.push(ImageEntry {
            address: master.address,
            width: master.rendered_width,
            height: master.rendered_height,
            edit: master.edit.as_ref().map(|edit| ImageEdit {
                fit: edit.fit.clone(),
                filter: edit.filter.clone(),
            }),
            source: ImageSource {
                file: ImageSourceFile {
                    path: path_for_json,
                    byte_size: master.source_byte_size,
                    mtime: master.source_mtime,
                },
            },
        });
    }

    Ok(entries)
}

/// The root entity as the hooks returned it, before images are rendered.
///
/// Every field is already the typed lock shape except `images` and `nodes`,
/// which still hold the spec tables a hook wrote. Deserializing once here means
/// the compile never mutates an untyped tree.
#[derive(Deserialize)]
struct RawEntity {
    id: String,
    location: EntityLocation,
    #[serde(default)]
    tags: Tags,
    #[serde(default)]
    objects: Objects,
    #[serde(default)]
    images: RawImages,
    #[serde(default)]
    nodes: BTreeMap<String, Vec<RawNode>>,
}

impl RawEntity {
    /// Renders every image and turns the raw tree into the typed lock entity.
    fn into_lock(
        self,
        root: &Path,
        cache_root: &Path,
        deps: &mut Vec<PathBuf>,
    ) -> Result<datamile_lock::EntityLock> {
        let mut nodes = BTreeMap::new();
        for (name, children) in self.nodes {
            let mut rendered = Vec::with_capacity(children.len());
            for child in children {
                rendered.push(child.into_lock(root, cache_root, deps)?);
            }
            nodes.insert(name, rendered);
        }

        Ok(datamile_lock::EntityLock {
            id: self.id,
            location: self.location,
            tags: self.tags,
            objects: self.objects,
            images: render_images(root, cache_root, self.images, deps)?,
            nodes: Nodes::from_map(nodes),
        })
    }
}

/// One child node as a hook returned it.
#[derive(Deserialize)]
struct RawNode {
    #[serde(default)]
    location: Option<Location>,
    #[serde(default)]
    tags: Tags,
    #[serde(default)]
    objects: Objects,
    #[serde(default)]
    images: RawImages,
    #[serde(default)]
    nodes: BTreeMap<String, Vec<RawNode>>,
}

impl RawNode {
    fn into_lock(
        self,
        root: &Path,
        cache_root: &Path,
        deps: &mut Vec<PathBuf>,
    ) -> Result<NodeLock> {
        let mut nodes = BTreeMap::new();
        for (name, children) in self.nodes {
            let mut rendered = Vec::with_capacity(children.len());
            for child in children {
                rendered.push(child.into_lock(root, cache_root, deps)?);
            }
            nodes.insert(name, rendered);
        }

        Ok(NodeLock {
            location: self.location,
            tags: self.tags,
            objects: self.objects,
            images: render_images(root, cache_root, self.images, deps)?,
            nodes: Nodes::from_map(nodes),
        })
    }
}

/// The `images` table a hook returned, keyed by namespace.
///
/// One namespace holds either a single spec table or a list of them. Both shapes
/// arrive as the same typed list here, so the render step never sees a tree.
#[derive(Default)]
struct RawImages(BTreeMap<String, Vec<ParsedImage>>);

impl<'de> Deserialize<'de> for RawImages {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, Value>::deserialize(deserializer)?;
        let mut parsed = BTreeMap::new();

        for (namespace, spec) in raw {
            let specs = match spec {
                Value::Array(items) => items,
                single => vec![single],
            };

            let mut entries = Vec::with_capacity(specs.len());
            for one in &specs {
                entries
                    .push(parse_image_spec(one, &namespace).map_err(de::Error::custom)?);
            }
            parsed.insert(namespace, entries);
        }

        Ok(Self(parsed))
    }
}

/// Renders every namespace and drops the ones that produced no entry.
fn render_images(
    root: &Path,
    cache_root: &Path,
    images: RawImages,
    deps: &mut Vec<PathBuf>,
) -> Result<Images> {
    let mut rendered = BTreeMap::new();

    for (namespace, specs) in images.0 {
        let mut entries = Vec::new();
        for spec in &specs {
            entries.extend(render_entries(root, cache_root, &namespace, spec, deps)?);
        }
        rendered.insert(namespace, entries);
    }

    Ok(Images::from_map(rendered))
}
