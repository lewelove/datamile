use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use datamile_lock::{
    EntityLock, Images, Location, LockFile, Nodes, Objects, Steps, Tags,
};
use datamile_logic::{
    EntityChunks, EntityRecord, ImageEditMeta, ImageSpecMeta, ImageUpsert, LocationOwner,
};
use serde::Serialize;
use serde_json::value::RawValue;

use crate::lua_vm::MediaVm;
use crate::schema::{MediaNodeSchema, MediaRootSchema};

type ImageEntries = Vec<ImageUpsert>;
type ImageNamespaces = Vec<(String, String)>;

pub struct ParsedEntity {
    pub entity: EntityRecord,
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

/// The walk state that stays the same at every depth of one entity.
struct WalkCtx {
    /// Schema path from the root to the node being visited.
    path: Vec<(String, usize)>,
    locations: Vec<LocationOwner>,
}

/// The steps from the entity root to one node, using the lock shape
/// `nodes.<name>.<1-based index>`.
fn node_steps(path: &[(String, usize)]) -> Steps {
    let mut steps = Vec::with_capacity(path.len() * 3);
    for (name, index) in path {
        steps.push(datamile_lock::Step::Key("nodes".to_string()));
        steps.push(datamile_lock::Step::Key(name.clone()));
        steps.push(datamile_lock::Step::Index(index + 1));
    }
    steps
}

/// The canonical path of a location, or the stored path when it does not exist.
fn canonical_location(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn walk_nodes(
    nodes: &Nodes,
    schema_nodes: &BTreeMap<String, MediaNodeSchema>,
    ctx: &mut WalkCtx,
) {
    for (node_name, items) in nodes.iter() {
        let Some(schema) = schema_nodes.get(node_name) else {
            continue;
        };

        for (index, node) in items.iter().enumerate() {
            ctx.path.push((node_name.clone(), index));

            if let Some(location) = &node.location {
                let (path, is_file) = match location {
                    Location::Dir { path } => (path, false),
                    Location::File { path, .. } => (path, true),
                };
                ctx.locations.push(LocationOwner {
                    path: canonical_location(path),
                    steps: node_steps(&ctx.path),
                    is_file,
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
    vm: &MediaVm,
) -> Result<Option<ParsedEntity>> {
    let lock = match LockFile::from_json_str(media_type, &lock_json) {
        Ok(lock) => lock,
        Err(datamile_lock::LockError::MediaTypeMismatch { .. }) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let chunks = vm.build_entity_chunks(media_type, &lock_json)?;

    Ok(Some(from_lock(&lock, lock_json, schema, chunks)))
}

/// Turns a typed lock into the media-agnostic index records.
///
/// The lock is self-contained: the entity dir is its own `location`, so playable
/// URIs and image sources never need a path handed in from outside.
pub fn from_lock(
    lock: &LockFile,
    lock_json: Arc<str>,
    schema: &MediaRootSchema,
    chunks: EntityChunks,
) -> ParsedEntity {
    let media_type = lock.media_type.clone();
    let entity = &lock.entity;
    let id = entity.id.clone();
    // A parsed entity location is always an absolute dir.
    let root = entity.location.path().to_path_buf();

    let mut walk = WalkCtx {
        path: Vec::new(),
        locations: vec![LocationOwner {
            path: canonical_location(&root),
            steps: Vec::new(),
            is_file: false,
        }],
    };
    walk_nodes(&entity.nodes, &schema.nodes, &mut walk);
    let locations = walk.locations;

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
        search_texts: entity
            .tags
            .text_values()
            .into_iter()
            .map(|text| text.to_lowercase())
            .collect(),
        locations,
        image_namespaces,
        chunks,
    };

    ParsedEntity {
        entity: record,
        images,
    }
}
