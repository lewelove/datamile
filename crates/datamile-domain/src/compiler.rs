use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alphanumeric_sort::compare_str;
use anyhow::{Context, Result, bail};
use datamile_fs::SelfWrites;
use datamile_images::{
    FilterType, FitMode, ImageError, ImageSpec, MAX_IMAGE_DIMENSION, parse_filter,
    parse_fit_mode, render_master_cached,
};
use datamile_lock::{
    EntityKey, EntityLocation, ImageEdit, ImageEntry, ImageSource, ImageSourceFile,
    Images, Info, Location, LockFile, NodeLock, Nodes, Objects, Tags, lock_path,
};
use datamile_logic::EntityChunks;
use serde::Deserialize;

use crate::lua_sort::lua_to_sort_key;
use crate::lua_vm::MediaVm;
use crate::stat::FileStat;

/// One compiled root, ready to write and ingest.
#[derive(Debug, Clone)]
pub struct CompiledRoot {
    pub dir: PathBuf,
    /// The typed lock, so ingest never re-parses what the compiler just built.
    pub lock: LockFile,
    /// The same lock serialized once, for [`LockFile::write_if_changed`] and
    /// for the entity record's `raw_json`.
    pub lock_json: Arc<str>,
    /// The Entity's full-lock and read bytecode chunks built from `lock_json`.
    pub(crate) chunks: EntityChunks,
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
    let owner = format!("d.node '{name}'");
    let mut entries = Vec::new();

    for (index, item) in items.sequence_values::<mlua::Table>().enumerate() {
        let item = item?;
        // No sidecar means the node declared no `sort`; keep `select` order.
        let Some(sidecar) = item.get::<Option<mlua::Table>>(SORT_SIDECAR)? else {
            return Ok(());
        };

        let raw: mlua::Value = sidecar.get("key")?;
        entries.push((
            lua_to_sort_key(&raw, &owner)?,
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
        mlua::Value::Number(number) if !number.is_finite() => Err(mlua::Error::runtime(
            format!("tag '{name}': numbers must be finite"),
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
    engine: &MediaVm,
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
    engine: &MediaVm,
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
    engine: &MediaVm,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
    active_writes: Option<&SelfWrites>,
    mode: WriteMode,
) -> Result<CompiledRoot> {
    let root_canon = root_dir
        .canonicalize()
        .unwrap_or_else(|_| root_dir.to_path_buf());

    engine.clear_entity_memo();
    engine.clear_dependencies();
    engine.clear_entity_env()?;

    // Held until this function returns, `?` included: a lock is never an input.
    let _compile_guard = engine.compile_guard()?;

    let lua_value: mlua::Value = engine.with_working_dir(&root_canon, || {
        let compile_fn: mlua::Function =
            engine.lua.globals().get("__DATAMILE_COMPILE_ROOT")?;

        Ok(compile_fn.call((media_type, root_canon.to_string_lossy()))?)
    })?;
    let image_tree = if let mlua::Value::Table(root) = &lua_value {
        apply_node_sorts(root)?;
        reject_non_finite_tags(root)?;
        let owner = format!("d.media '{media_type}'");
        take_images(root, &owner).context("Compiled root is not a valid lock entity")?
    } else {
        ImageTree::default()
    };
    // One typed deserialization straight from the Lua table: no JSON tree in
    // between. The image specs were removed and validated just above.
    let raw: RawEntity = engine
        .decode(lua_value)
        .context("Compiled root is not a valid lock entity")?;

    if raw.id.is_empty() {
        bail!("Compiled root has no id");
    }

    let mut external_deps: Vec<PathBuf> = engine
        .take_dependencies()
        .into_iter()
        .filter(|dep| !dep.starts_with(&root_canon))
        .collect();
    external_deps.sort();

    let entity = raw.into_lock(
        &mut RenderCtx {
            root: &root_canon,
            cache_root,
            deps: &mut external_deps,
        },
        image_tree,
    )?;
    external_deps.sort();
    let lock = LockFile {
        media_type: media_type.to_string(),
        entity,
    };
    let lock_json = lock.to_json_pretty()?;
    let chunks = engine.build_entity_chunks(media_type, &lock_json)?;
    let lock_path = lock_path(&root_canon, media_type);

    let modified = match mode {
        WriteMode::Write => lock.write_if_changed(&root_canon, active_writes)?.modified,
        WriteMode::Preview => {
            std::fs::read_to_string(&lock_path).map_or(true, |old| old != lock_json)
        }
    };

    // A preview is never recorded, so only a written lock has a stat to report.
    let lock_stat = match mode {
        WriteMode::Write => FileStat::read(&std::fs::metadata(&lock_path)?)?,
        WriteMode::Preview => FileStat::default(),
    };

    engine.clear_entity_memo();

    Ok(CompiledRoot {
        dir: root_canon,
        lock,
        lock_json: Arc::from(lock_json),
        chunks,
        dependencies: external_deps,
        modified,
        lock_stat,
    })
}

/// The image specs and child image trees a hook returned, keyed like the lock.
///
/// The Lua table is read before `engine.decode`, because the typed lock shape
/// has no place for a spec. Each node's `images` entry is removed from the Lua
/// table, so the decode sees only the fields the lock owns.
#[derive(Default)]
struct ImageTree {
    images: BTreeMap<String, Vec<ParsedImage>>,
    nodes: BTreeMap<String, Vec<ImageTree>>,
}

/// One validated image spec, before its sources are rendered.
struct ParsedImage {
    edit: Option<ImageSpec>,
    sources: Vec<PathBuf>,
}

/// Reads and removes one entity's `images` tree from Lua.
///
/// The `images` key is cleared at every level, so the typed decode never sees
/// a spec table. Validation runs here and keeps the messages the tests pin.
fn take_images(entity: &mlua::Table, owner: &str) -> mlua::Result<ImageTree> {
    let images = match entity.get::<mlua::Value>("images")? {
        mlua::Value::Nil => BTreeMap::new(),
        mlua::Value::Table(table) => parse_image_namespaces(&table, owner)?,
        other => {
            return Err(mlua::Error::runtime(format!(
                "'images' must be a table, got {}",
                other.type_name()
            )));
        }
    };
    entity.raw_set("images", mlua::Value::Nil)?;

    let mut nodes = BTreeMap::new();
    if let Some(node_table) = entity.get::<Option<mlua::Table>>("nodes")? {
        for pair in node_table.pairs::<String, mlua::Table>() {
            let (name, items) = pair?;
            let child_owner = format!("d.node '{name}'");
            let mut children = Vec::new();
            for item in items.sequence_values::<mlua::Table>() {
                children.push(take_images(&item?, &child_owner)?);
            }
            nodes.insert(name, children);
        }
    }

    Ok(ImageTree { images, nodes })
}

/// Names one image field in a validation error: the declaration owner and the
/// image namespace.
struct ImageLabel<'a> {
    owner: &'a str,
    namespace: &'a str,
}

impl ImageLabel<'_> {
    fn error(&self, detail: &str) -> mlua::Error {
        mlua::Error::runtime(format!("image '{}': {detail}", self.namespace))
    }
}

/// Reads every image namespace in name order, so two bad specs always report
/// the same one.
fn parse_image_namespaces(
    table: &mlua::Table,
    owner: &str,
) -> mlua::Result<BTreeMap<String, Vec<ParsedImage>>> {
    let mut namespaces = Vec::new();
    for pair in table.pairs::<String, mlua::Value>() {
        namespaces.push(pair?);
    }
    namespaces.sort_by(|a, b| a.0.cmp(&b.0));

    let mut parsed = BTreeMap::new();
    for (namespace, value) in namespaces {
        let label = ImageLabel {
            owner,
            namespace: &namespace,
        };
        parsed.insert(namespace.clone(), parse_image_specs(value, &label)?);
    }

    Ok(parsed)
}

/// Reads one namespace: a single spec table or a list of them.
fn parse_image_specs(
    value: mlua::Value,
    label: &ImageLabel<'_>,
) -> mlua::Result<Vec<ParsedImage>> {
    let mlua::Value::Table(table) = value else {
        return Err(label.error("expected table"));
    };

    if !is_sequence(&table)? {
        return Ok(vec![parse_image_spec(&table, label)?]);
    }

    let mut specs = Vec::new();
    for item in table.sequence_values::<mlua::Value>() {
        let mlua::Value::Table(spec) = item? else {
            return Err(label.error("expected table"));
        };
        specs.push(parse_image_spec(&spec, label)?);
    }

    Ok(specs)
}

/// Reads one spec table and validates its fields.
fn parse_image_spec(
    table: &mlua::Table,
    label: &ImageLabel<'_>,
) -> mlua::Result<ParsedImage> {
    let mut edit = None;
    let mut sources = None;
    let mut unknown = Vec::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        match key.as_str() {
            "edit" => edit = Some(value),
            "sources" => sources = Some(value),
            _ => unknown.push(key),
        }
    }

    if let Some(key) = unknown.first() {
        return match key.as_str() {
            "fit" | "filter" => {
                Err(label
                    .error(&format!("top-level '{key}' must be moved inside 'edit'")))
            }
            other => Err(label.error(&format!("unknown key '{other}'"))),
        };
    }

    let edit = match edit {
        Some(value) => Some(parse_edit(value, label.namespace)?),
        None => None,
    };
    let sources = match sources {
        Some(value) => parse_sources(value, label)?,
        None => Vec::new(),
    };

    Ok(ParsedImage { edit, sources })
}

/// Reads the resize table. `edit` is a presence switch: absent copies the
/// source, present resizes it.
fn parse_edit(value: mlua::Value, namespace: &str) -> mlua::Result<ImageSpec> {
    let mlua::Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'edit' must be a table"
        )));
    };

    let mut fit = None;
    let mut filter = None;
    let mut unknown = Vec::new();

    for pair in table.pairs::<String, mlua::Value>() {
        let (key, value) = pair?;
        match key.as_str() {
            "fit" => fit = Some(value),
            "filter" => filter = Some(value),
            _ => unknown.push(key),
        }
    }

    if fit.is_none() && filter.is_none() && unknown.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'edit' must not be empty"
        )));
    }
    if let Some(key) = unknown.first() {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': unknown key '{key}' in 'edit'"
        )));
    }

    let Some(fit) = fit else {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'fit' must be a [mode, w, h] tuple"
        )));
    };
    let (fit_mode, target_width, target_height) = parse_fit(fit, namespace)?;

    let filter_type = match filter {
        None => FilterType::CatmullRom,
        Some(value) => match string_value(&value)? {
            Some(filter) => parse_filter(&filter).ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "image '{namespace}': missing or unknown filter"
                ))
            })?,
            None => {
                return Err(mlua::Error::runtime(format!(
                    "image '{namespace}': missing or unknown filter"
                )));
            }
        },
    };

    Ok(ImageSpec {
        fit_mode,
        target_width,
        target_height,
        filter_type,
    })
}

/// Reads one `fit` value: a Lua sequence of exactly `[mode, w, h]`.
fn parse_fit(value: mlua::Value, namespace: &str) -> mlua::Result<(FitMode, u32, u32)> {
    let mlua::Value::Table(table) = value else {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'fit' must be a [mode, w, h] tuple"
        )));
    };
    if !is_sequence(&table)? {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'fit' must be a [mode, w, h] tuple"
        )));
    }

    let mut items = Vec::new();
    for item in table.sequence_values::<mlua::Value>() {
        items.push(item?);
    }
    if items.len() != 3 {
        return Err(mlua::Error::runtime(format!(
            "image '{namespace}': 'fit' must contain exactly 3 elements"
        )));
    }

    let mode = string_value(&items[0])?
        .as_deref()
        .and_then(parse_fit_mode)
        .ok_or_else(|| {
            mlua::Error::runtime(format!("image '{namespace}': unknown fit mode"))
        })?;

    let dimension = |value: &mlua::Value, axis: &str| -> mlua::Result<u32> {
        let number = integer_value(value).and_then(|number| u32::try_from(number).ok());
        number
            .filter(|n| (1..=MAX_IMAGE_DIMENSION).contains(n))
            .ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "image '{namespace}': invalid {axis} dimension"
                ))
            })
    };

    Ok((
        mode,
        dimension(&items[1], "width")?,
        dimension(&items[2], "height")?,
    ))
}

/// Reads `sources`: a path, a list of paths, or an empty list.
///
/// A non-empty source must be absolute after expanding a leading tilde. A
/// relative source fails and names the owner, namespace, and raw path.
fn parse_sources(
    value: mlua::Value,
    label: &ImageLabel<'_>,
) -> mlua::Result<Vec<PathBuf>> {
    let invalid = || label.error("'sources' must be a string or list of strings");

    match value {
        mlua::Value::String(text) => {
            let path = text.to_str()?;
            Ok(admit_source(&path, label)?.into_iter().collect())
        }
        mlua::Value::Table(table) => {
            if !is_sequence(&table)? {
                return Err(invalid());
            }

            let mut sources = Vec::new();
            for item in table.sequence_values::<mlua::Value>() {
                let Some(path) = string_value(&item?)? else {
                    return Err(invalid());
                };
                if let Some(source) = admit_source(&path, label)? {
                    sources.push(source);
                }
            }
            Ok(sources)
        }
        _ => Err(invalid()),
    }
}

/// Admits one non-empty image source path, or skips an empty one.
fn admit_source(raw: &str, label: &ImageLabel<'_>) -> mlua::Result<Option<PathBuf>> {
    if raw.is_empty() {
        return Ok(None);
    }

    let expanded = datamile_fs::expand_path(raw);
    if !expanded.is_absolute() {
        return Err(mlua::Error::runtime(format!(
            "{} image '{}' source must be an absolute path: {raw}",
            label.owner, label.namespace
        )));
    }

    Ok(Some(expanded))
}

/// A Lua table is a sequence when it holds only the keys `1..=#table`.
fn is_sequence(table: &mlua::Table) -> mlua::Result<bool> {
    let raw_len = table.raw_len();
    let mut pair_count = 0;

    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, _) = pair?;
        pair_count += 1;

        let index = match key {
            mlua::Value::Integer(number) => usize::try_from(number).ok(),
            _ => None,
        };
        if !index.is_some_and(|index| (1..=raw_len).contains(&index)) {
            return Ok(false);
        }
    }

    Ok(pair_count == raw_len)
}

/// Reads a Lua string, or returns `None` for any other value type.
fn string_value(value: &mlua::Value) -> mlua::Result<Option<String>> {
    match value {
        mlua::Value::String(text) => Ok(Some(text.to_str()?.to_string())),
        _ => Ok(None),
    }
}

/// Reads a Lua whole number, or returns `None` for any other value type.
fn integer_value(value: &mlua::Value) -> Option<i64> {
    match value {
        mlua::Value::Integer(number) => Some(*number),
        _ => None,
    }
}

/// What every image render needs: the Entity root for dependency checks, the
/// master cache, and the external dependencies collected so far.
struct RenderCtx<'a> {
    root: &'a Path,
    cache_root: &'a Path,
    deps: &'a mut Vec<PathBuf>,
}

fn render_entries(
    ctx: &mut RenderCtx<'_>,
    namespace: &str,
    parsed: &ParsedImage,
) -> Result<Vec<ImageEntry>> {
    let mut entries = Vec::new();
    for source in &parsed.sources {
        let Ok(canonical) = source.canonicalize() else {
            continue;
        };
        if !canonical.is_file() {
            continue;
        }

        let master = match render_master_cached(
            &canonical,
            parsed.edit.as_ref(),
            ctx.cache_root,
        ) {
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

        if !canonical.starts_with(ctx.root) && !ctx.deps.contains(&canonical) {
            ctx.deps.push(canonical.clone());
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
                    path: canonical,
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
/// Every field is already the typed lock shape. The image specs were taken out
/// of the Lua table before this decode, so the tree holds only lock fields.
#[derive(Deserialize)]
struct RawEntity {
    id: String,
    location: EntityLocation,
    #[serde(default)]
    tags: Tags,
    #[serde(default)]
    info: Info,
    #[serde(default)]
    objects: Objects,
    #[serde(default)]
    nodes: BTreeMap<String, Vec<RawNode>>,
}

impl RawEntity {
    /// Renders every image and turns the raw tree into the typed lock entity.
    fn into_lock(
        self,
        ctx: &mut RenderCtx<'_>,
        images: ImageTree,
    ) -> Result<datamile_lock::EntityLock> {
        Ok(datamile_lock::EntityLock {
            id: self.id,
            location: self.location,
            tags: self.tags,
            info: self.info,
            objects: self.objects,
            images: render_images(ctx, images.images)?,
            nodes: render_nodes(ctx, self.nodes, images.nodes)?,
        })
    }
}

/// Converts one node namespace map, rendering the children bottom-up.
fn render_nodes(
    ctx: &mut RenderCtx<'_>,
    nodes: BTreeMap<String, Vec<RawNode>>,
    mut images: BTreeMap<String, Vec<ImageTree>>,
) -> Result<Nodes> {
    let mut rendered = BTreeMap::new();

    for (name, children) in nodes {
        let child_images = images
            .remove(&name)
            .with_context(|| format!("node list '{name}' has no image tree"))?;
        if child_images.len() != children.len() {
            bail!("node list '{name}' changed between image extraction and decode");
        }

        let mut converted = Vec::with_capacity(children.len());
        for (child, image_tree) in children.into_iter().zip(child_images) {
            converted.push(child.into_lock(ctx, image_tree)?);
        }
        rendered.insert(name, converted);
    }

    Ok(Nodes::from_map(rendered))
}

/// One child node as a hook returned it.
#[derive(Deserialize)]
struct RawNode {
    #[serde(default)]
    location: Option<Location>,
    #[serde(default)]
    tags: Tags,
    #[serde(default)]
    info: Info,
    #[serde(default)]
    objects: Objects,
    #[serde(default)]
    nodes: BTreeMap<String, Vec<RawNode>>,
}

impl RawNode {
    fn into_lock(self, ctx: &mut RenderCtx<'_>, images: ImageTree) -> Result<NodeLock> {
        Ok(NodeLock {
            location: self.location,
            tags: self.tags,
            info: self.info,
            objects: self.objects,
            images: render_images(ctx, images.images)?,
            nodes: render_nodes(ctx, self.nodes, images.nodes)?,
        })
    }
}

/// Renders every namespace and drops the ones that produced no entry.
fn render_images(
    ctx: &mut RenderCtx<'_>,
    images: BTreeMap<String, Vec<ParsedImage>>,
) -> Result<Images> {
    let mut rendered = BTreeMap::new();

    for (namespace, specs) in images {
        let mut entries = Vec::new();
        for spec in &specs {
            entries.extend(render_entries(ctx, &namespace, spec)?);
        }
        rendered.insert(namespace, entries);
    }

    Ok(Images::from_map(rendered))
}
