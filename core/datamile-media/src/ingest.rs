use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use datamile_lock::{
    EntityLock, Images, Location, LockFile, NodeLock, Nodes, Objects, Tags,
};
use datamile_logic::{
    EntityRecord, ImageEditMeta, ImageSpecMeta, ImageUpsert, PlayableLookupItem,
    PlayableMeta, tag_text,
};
use serde::Serialize;
use serde_json::Value;
use serde_json::value::RawValue;

use crate::schema::{MediaNodeSchema, MediaRootSchema};

type ImageEntries = Vec<ImageUpsert>;
type ImageNamespaces = Vec<(String, String)>;

pub struct ParsedEntity {
    pub entity: EntityRecord,
    /// The lock the record was built from, so callers need no second parse.
    pub lock: LockFile,
    pub playables: Vec<PlayableLookupItem>,
    pub images: ImageEntries,
}

/// The compact per-entity payload the WebSocket init and update carry.
#[derive(Serialize)]
struct SurfaceEntity<'a> {
    id: &'a str,
    path: String,
    tags: &'a Tags,
    objects: &'a Objects,
    images: &'a Images,
}

/// Every scalar/list tag value, lowercased, for generic search.
fn search_texts(tags: &Tags) -> Vec<String> {
    let Ok(Value::Object(tags)) = serde_json::to_value(tags) else {
        return Vec::new();
    };

    tags.values()
        .filter_map(|value| tag_text(Some(value)))
        .map(|text| text.to_lowercase())
        .collect()
}

/// An MPD URI is the playable file's absolute location with `music_directory`
/// subtracted. When the file is not under it, the absolute path goes out as-is
/// and MPD refuses it: one error, one log line, no guessing here.
fn mpd_uri(root: &Path, rel: &Path, music_directory: Option<&Path>) -> String {
    let path_fs = if rel.is_absolute() {
        rel.to_path_buf()
    } else {
        root.join(rel)
    };

    music_directory
        .and_then(|base| path_fs.strip_prefix(base).ok())
        .unwrap_or(&path_fs)
        .to_string_lossy()
        .to_string()
}

/// One `info` object field as text.
///
/// Object normalization drops empty values before this runs, so a present field
/// carries text. `None` means the key is absent or holds a value that is not
/// text.
fn info_text(info: Option<&Value>, key: &str) -> Option<String> {
    match info?.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// One `info` object field as a whole number, matching how a tag reads.
fn info_number(info: Option<&Value>, key: &str) -> Option<u64> {
    match info?.get(key)? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

/// Copies the six fields the MPD bridge reads out of one playable node.
///
/// The key fallbacks match what the bridge used to probe from raw JSON:
/// `artist` before `albumartist`, `track_no` before `tracknumber`, and
/// `disc_no` before `discnumber`. A probed `info` duration wins over the tag,
/// and a missing disc is disc 1, as MPD reports it.
pub(crate) fn playable_meta(node: &NodeLock) -> PlayableMeta {
    let info = node.objects.get("info");

    PlayableMeta {
        title: node.tags.text("title"),
        artist: node
            .tags
            .text("artist")
            .or_else(|| node.tags.text("albumartist")),
        track_no: node
            .tags
            .number("track_no")
            .or_else(|| node.tags.number("tracknumber"))
            .unwrap_or(0),
        disc_no: node
            .tags
            .number("disc_no")
            .or_else(|| node.tags.number("discnumber"))
            .unwrap_or(1),
        duration: info_text(info, "duration_formatted")
            .or_else(|| node.tags.text("duration"))
            .unwrap_or_default(),
        duration_ms: info_number(info, "duration_milliseconds")
            .or_else(|| node.tags.number("duration_ms"))
            .or_else(|| node.tags.number("duration_milliseconds"))
            .unwrap_or(0),
    }
}

/// The walk state that stays the same at every depth of one entity.
///
/// The node list and its schema change on each level, so they stay arguments.
/// Everything else is invariant for the whole entity and travels here.
struct WalkCtx<'a> {
    root: &'a Path,
    media_type: &'a str,
    id: &'a str,
    music_directory: Option<&'a Path>,
    /// Schema path from the root to the node being visited.
    path: Vec<(String, usize)>,
    playables: Vec<PlayableLookupItem>,
}

fn walk_nodes(
    nodes: &Nodes,
    schema_nodes: &BTreeMap<String, MediaNodeSchema>,
    ctx: &mut WalkCtx<'_>,
) {
    for (node_name, items) in nodes.iter() {
        let Some(schema) = schema_nodes.get(node_name) else {
            continue;
        };

        for (index, node) in items.iter().enumerate() {
            ctx.path.push((node_name.clone(), index));

            if let Some(Location::File { path, .. }) = &node.location
                && !path.as_os_str().is_empty()
            {
                ctx.playables.push(PlayableLookupItem {
                    media_type: ctx.media_type.to_string(),
                    media_id: ctx.id.to_string(),
                    node_index: index,
                    node_path: ctx.path.clone(),
                    path: mpd_uri(ctx.root, path, ctx.music_directory),
                    meta: playable_meta(node),
                });
            }

            walk_nodes(&node.nodes, &schema.nodes, ctx);

            ctx.path.pop();
        }
    }
}

fn parse_images(entity: &EntityLock, root: &Path) -> (ImageEntries, ImageNamespaces) {
    let mut images = Vec::new();
    let mut namespaces = Vec::new();

    for (namespace, entries) in entity.images.iter() {
        for entry in entries {
            // A missing `edit` means the master is an untouched copy, so the
            // daemon rebuilds it without a spec. When it is present, the entry's
            // rendered size is all a rebuild needs: both fit modes resample the
            // source straight to it.
            let edit = entry.edit.as_ref().map(|edit| ImageEditMeta {
                fit: edit.fit.clone(),
                filter: edit.filter.clone(),
                width: entry.width,
                height: entry.height,
            });

            // The cold-cache recovery path reads the source without knowing the
            // entity, so a relative source is resolved here, once.
            let path = Path::new(&entry.source.file.path);
            let source = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };

            images.push(ImageUpsert {
                address: entry.address.clone(),
                spec: ImageSpecMeta { edit },
                source,
            });
            namespaces.push((namespace.clone(), entry.address.clone()));
        }
    }

    (images, namespaces)
}

/// Parses one `<type>.lock.json` read from disk and hands it to [`from_lock`].
///
/// Only a scan of existing lock files needs this: the compiler already holds the
/// typed lock and never re-parses its own output.
pub fn parse_lock(
    media_type: &str,
    lock_json: Arc<str>,
    schema: &MediaRootSchema,
    music_directory: Option<&Path>,
) -> Result<Option<ParsedEntity>> {
    let lock = match LockFile::from_json_str(media_type, &lock_json) {
        Ok(lock) => lock,
        Err(datamile_lock::LockError::MediaTypeMismatch { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };

    Ok(Some(from_lock(lock, lock_json, schema, music_directory)))
}

/// Turns a typed lock into the media-agnostic index records.
///
/// The lock is self-contained: the entity dir is its own `location`, so playable
/// URIs and image sources never need a path handed in from outside.
pub fn from_lock(
    lock: LockFile,
    lock_json: Arc<str>,
    schema: &MediaRootSchema,
    music_directory: Option<&Path>,
) -> ParsedEntity {
    let media_type = lock.media_type.clone();
    let entity = &lock.entity;
    let id = entity.id.clone();
    // A parsed entity location is always an absolute dir.
    let root = entity.location.path().to_path_buf();

    let mut walk = WalkCtx {
        root: &root,
        media_type: &media_type,
        id: &id,
        music_directory,
        path: Vec::new(),
        playables: Vec::new(),
    };
    walk_nodes(&entity.nodes, &schema.nodes, &mut walk);
    let playables = walk.playables;

    let (images, image_namespaces) = parse_images(entity, &root);

    // `path` matches the entity dir that `GET /api/media/{type}` reports, so a
    // client can act on an entity without reading its lock.
    let surface = SurfaceEntity {
        id: &id,
        path: root.to_string_lossy().to_string(),
        tags: &entity.tags,
        objects: &entity.objects,
        images: &entity.images,
    };
    let dict_json = serde_json::to_string(&surface)
        .expect("a surface of strings and parsed tags always serializes");
    let dict_raw = RawValue::from_string(dict_json)
        .expect("the surface serializer always writes valid JSON");

    let record = EntityRecord {
        media_type,
        id: id.clone(),
        path: root,
        raw_json: lock_json,
        dict_raw,
        search_texts: search_texts(&entity.tags),
        playable_uris: playables.iter().map(|p| p.path.clone()).collect(),
        image_namespaces,
    };

    ParsedEntity {
        entity: record,
        lock,
        playables,
        images,
    }
}
