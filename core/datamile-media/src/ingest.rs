use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use datamile_lock::{
    EntityLock, Images, Location, LockFile, NodeLock, Nodes, Objects, Tags,
};
use datamile_logic::{
    EntityRecord, ImageEditMeta, ImageSpecMeta, ImageUpsert, PlayableLookupItem, tag_text,
};
use datamile_lua_domain::DomainLuaEngine;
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
    pub(crate) playables: Vec<PlayableLookupItem>,
    pub images: ImageEntries,
}

impl ParsedEntity {
    /// A failing logic hook leaves the entity unfiltered instead of dropping it.
    #[must_use]
    pub fn evaluate(&self, engine: &DomainLuaEngine) -> Value {
        engine
            .evaluate_logic(&self.lock.media_type, &self.lock.entity)
            .unwrap_or_else(|_| serde_json::json!({}))
    }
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

fn playable_meta(node: &NodeLock) -> Value {
    let mut meta = match serde_json::to_value(&node.tags) {
        Ok(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };

    if let Some(info) = node.objects.get("info") {
        let duration = info.get("duration_formatted").cloned();
        let duration_ms = info.get("duration_milliseconds").cloned();
        meta.insert("info".to_string(), info.clone());
        if let Some(duration) = duration {
            meta.insert("duration".to_string(), duration);
        }
        if let Some(duration) = duration_ms {
            meta.insert("duration_ms".to_string(), duration);
        }
    }

    Value::Object(meta)
}

#[allow(
    clippy::too_many_arguments,
    reason = "walk state is threaded explicitly to avoid a mutable visitor struct"
)]
fn walk_nodes(
    nodes: &Nodes,
    schema_nodes: &BTreeMap<String, MediaNodeSchema>,
    root: &Path,
    media_type: &str,
    id: &str,
    music_directory: Option<&Path>,
    path_acc: &mut Vec<(String, usize)>,
    out: &mut Vec<PlayableLookupItem>,
) {
    for (node_name, items) in nodes.iter() {
        let Some(schema) = schema_nodes.get(node_name) else {
            continue;
        };

        for (index, node) in items.iter().enumerate() {
            path_acc.push((node_name.clone(), index));

            if let Some(Location::File { path, .. }) = &node.location
                && !path.as_os_str().is_empty()
            {
                out.push(PlayableLookupItem {
                    media_type: media_type.to_string(),
                    media_id: id.to_string(),
                    node_index: index,
                    node_path: path_acc.clone(),
                    path: mpd_uri(root, path, music_directory),
                    meta: playable_meta(node),
                });
            }

            walk_nodes(
                &node.nodes,
                &schema.nodes,
                root,
                media_type,
                id,
                music_directory,
                path_acc,
                out,
            );

            path_acc.pop();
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

    Ok(Some(from_lock(lock, lock_json, schema, music_directory)?))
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
) -> Result<ParsedEntity> {
    let media_type = lock.media_type.clone();
    let entity = &lock.entity;
    let id = entity.id.clone();
    // A parsed entity location is always an absolute dir.
    let root = entity.location.path().to_path_buf();

    let mut playables = Vec::new();
    walk_nodes(
        &entity.nodes,
        &schema.nodes,
        &root,
        &media_type,
        &id,
        music_directory,
        &mut Vec::new(),
        &mut playables,
    );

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
    let dict_raw = RawValue::from_string(serde_json::to_string(&surface)?)?;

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

    Ok(ParsedEntity {
        entity: record,
        lock,
        playables,
        images,
    })
}
