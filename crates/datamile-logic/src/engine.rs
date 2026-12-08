use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_lock::EntityKey;
use roaring::RoaringBitmap;
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{LogicManifest, SortKey};

/// The resize that produced an image, or `None` for an untouched copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSpecMeta {
    pub edit: Option<ImageEditMeta>,
}

/// Rendering parameters shared by every owner of one content address.
///
/// `width` and `height` are the rendered size copied from the lock entry, so a
/// rebuild renders straight to that size instead of resolving a box again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageEditMeta {
    pub fit: String,
    pub filter: String,
    pub width: u32,
    pub height: u32,
}

/// The cold-cache recovery data for one content address: how to render it and
/// every source image that produced it.
#[derive(Clone, Debug)]
pub struct CachedImageLookup {
    pub spec: ImageSpecMeta,
    pub sources: Vec<(EntityKey, PathBuf)>,
}

/// One image upsert: content address, rendering spec, absolute source path.
#[derive(Clone, Debug)]
pub struct ImageUpsert {
    pub address: String,
    pub spec: ImageSpecMeta,
    pub source: PathBuf,
}

/// One indexed media item, whatever its media type is.
#[derive(Clone, Debug)]
pub struct EntityRecord {
    pub media_type: String,
    pub id: String,
    pub path: PathBuf,
    pub raw_json: Arc<str>,
    pub dict_raw: Box<RawValue>,
    /// Lowercased strings the search filter matches against.
    pub search_texts: Vec<String>,
    pub playable_uris: Vec<String>,
    pub image_namespaces: Vec<(String, String)>,
}

/// The six track fields the MPD bridge reads from a playable node.
///
/// The rest of the node's tags stay out on purpose. One entry is kept for every
/// track in the library, and lyrics alone can be several kilobytes each, so
/// copying them here would cost RAM for text no client reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlayableMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub track_no: u64,
    pub disc_no: u64,
    pub duration: String,
    pub duration_ms: u64,
}

/// One playable node inside an entity, keyed in the lookup by its MPD URI.
#[derive(Clone, Debug, Serialize)]
pub struct PlayableLookupItem {
    pub media_type: String,
    pub media_id: String,
    pub node_index: usize,
    /// Schema path from the root, e.g. `[("track", 0)]`.
    pub node_path: Vec<(String, usize)>,
    pub path: String,
    /// The compact fields a consumer reads without parsing the lock.
    pub meta: PlayableMeta,
}

/// One entity's logic hook results, already typed.
///
/// The caches are built from these fields, so a hook result never travels as a
/// JSON map. A library, filter or shelf appears only when its hook returned
/// `true`.
#[derive(Clone, Debug, Default)]
pub struct EvaluatedEntity {
    pub libraries: BTreeSet<String>,
    pub filters: BTreeSet<String>,
    pub shelves: BTreeSet<String>,
    /// The bucket names each grouper returned, in the order the hook gave them.
    pub groupers: HashMap<String, Vec<String>>,
    pub orders: HashMap<String, SortKey>,
    pub shelf_sorts: HashMap<String, SortKey>,
}

/// One entity's stored input for a logic evaluation pass.
///
/// `media_type` and `raw_json` are refcount clones of values the index already
/// holds, so reading these inputs does no JSON work. `uid` keys the result that
/// [`LogicEngine::apply_evaluations`] receives.
#[derive(Clone, Debug)]
pub struct EvaluationInput {
    pub uid: u32,
    pub media_type: Arc<str>,
    pub raw_json: Arc<str>,
}

/// Everything the engine knows about one media type. Ids, paths, bitmaps and
/// Lua results never leak across types.
#[derive(Default)]
pub(crate) struct TypeIndex {
    pub media_type: String,
    pub entities: HashMap<u32, EntityRecord>,
    pub(crate) id_to_uid: HashMap<String, u32>,
    pub(crate) path_to_uid: HashMap<PathBuf, u32>,
    pub(crate) libraries_cache: HashMap<String, RoaringBitmap>,
    pub(crate) filters_cache: HashMap<String, RoaringBitmap>,
    pub(crate) groupers_cache: HashMap<String, HashMap<String, RoaringBitmap>>,
    pub(crate) orders_cache: HashMap<String, Vec<u32>>,
    pub(crate) shelves_cache: HashMap<String, Vec<u32>>,
    pub(crate) evaluated_logic: HashMap<u32, EvaluatedEntity>,
}

pub struct LogicEngine {
    pub(crate) config_path: PathBuf,
    pub manifest: LogicManifest,
    pub(crate) types: HashMap<String, TypeIndex>,
    pub image_lookup: HashMap<String, CachedImageLookup>,
    /// Every owner of one playable URI: the same file may compile under several
    /// media types.
    pub playable_lookup: HashMap<String, Vec<PlayableLookupItem>>,
    pub(crate) next_uid: u32,
}

impl LogicEngine {
    #[must_use]
    pub fn new(config_path: PathBuf, manifest: LogicManifest) -> Self {
        Self {
            config_path,
            manifest,
            types: HashMap::new(),
            image_lookup: HashMap::new(),
            playable_lookup: HashMap::new(),
            next_uid: 1,
        }
    }

    /// Every indexed entity's stored input for one evaluation pass.
    ///
    /// The caller evaluates these outside the engine, then hands the typed
    /// results back with [`Self::apply_evaluations`]. Nothing here parses JSON
    /// or touches the Lua VM.
    #[must_use]
    pub fn evaluation_inputs(&self) -> Vec<EvaluationInput> {
        let mut inputs = Vec::with_capacity(self.entity_count());

        for (media_type, index) in &self.types {
            // One handle per media type, then a refcount increment per entity.
            let media_type: Arc<str> = Arc::from(media_type.as_str());

            for (&uid, record) in &index.entities {
                inputs.push(EvaluationInput {
                    uid,
                    media_type: Arc::clone(&media_type),
                    raw_json: Arc::clone(&record.raw_json),
                });
            }
        }

        inputs
    }

    /// Applies one evaluation pass and rebuilds every cache.
    ///
    /// `results` is keyed by the `uid` that [`Self::evaluation_inputs`]
    /// returned. An entity with no result keeps no evaluation, so a failed hook
    /// drops the stale result instead of serving it. The config path, manifest
    /// and results are swapped before the caches rebuild, so no query sees
    /// half-reloaded state.
    pub fn apply_evaluations(
        &mut self,
        config_path: &Path,
        manifest: LogicManifest,
        mut results: HashMap<u32, EvaluatedEntity>,
    ) {
        for index in self.types.values_mut() {
            let mut evaluated = HashMap::with_capacity(index.entities.len());

            for &uid in index.entities.keys() {
                if let Some(result) = results.remove(&uid) {
                    evaluated.insert(uid, result);
                }
            }

            index.evaluated_logic = evaluated;
        }

        self.config_path = config_path.to_path_buf();
        self.manifest = manifest;
        self.build_cache();
    }

    pub fn clear(&mut self) {
        self.types.clear();
        self.image_lookup.clear();
        self.playable_lookup.clear();
        self.next_uid = 1;
    }

    #[must_use]
    pub fn media_types(&self) -> Vec<(String, usize)> {
        let mut types: Vec<(String, usize)> = self
            .types
            .iter()
            .map(|(media_type, index)| (media_type.clone(), index.entities.len()))
            .collect();
        types.sort();
        types
    }

    /// Every entity across every media type, for whole-library payloads.
    pub fn all_entities(&self) -> impl Iterator<Item = &EntityRecord> {
        self.types
            .values()
            .flat_map(|index| index.entities.values())
    }

    /// Every indexed entity as its key.
    ///
    /// A watcher compares changed paths against these keys instead of holding
    /// the whole index, so this is the only shape it needs.
    #[must_use]
    pub fn entity_keys(&self) -> std::collections::BTreeSet<EntityKey> {
        self.all_entities()
            .map(|record| EntityKey {
                media_type: record.media_type.clone(),
                dir: record.path.clone(),
            })
            .collect()
    }

    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.types.values().map(|index| index.entities.len()).sum()
    }

    pub fn remove_entity_by_type_and_path(
        &mut self,
        media_type: &str,
        path: &Path,
    ) -> Option<String> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let index = self.types.get(media_type)?;
        let uid = *index.path_to_uid.get(&canon)?;
        let id = index.entities.get(&uid)?.id.clone();

        self.remove_entity_by_id(media_type, &id);
        Some(id)
    }

    pub(crate) fn remove_entity_by_id(&mut self, media_type: &str, id: &str) {
        let Some(index) = self.types.get_mut(media_type) else {
            return;
        };
        let Some(uid) = index.id_to_uid.remove(id) else {
            return;
        };

        index.evaluated_logic.remove(&uid);

        if let Some(record) = index.entities.remove(&uid) {
            index.path_to_uid.remove(&record.path);

            let key = EntityKey {
                media_type: media_type.to_string(),
                dir: record.path.clone(),
            };

            for uri in &record.playable_uris {
                self.forget_playable_owner(uri, media_type, &record.id);
            }

            for (_, addr) in &record.image_namespaces {
                self.forget_image_owner(addr, &key);
            }
        }
    }

    /// Drops one media type's ownership of a playable URI, keeping the other
    /// owners of the same file.
    fn forget_playable_owner(&mut self, uri: &str, media_type: &str, id: &str) {
        let Some(items) = self.playable_lookup.get_mut(uri) else {
            return;
        };

        items.retain(|item| item.media_type != media_type || item.media_id != id);
        if items.is_empty() {
            self.playable_lookup.remove(uri);
        }
    }

    /// Drops one entity's source from a content address, keeping every other
    /// owner that renders the same address.
    fn forget_image_owner(&mut self, address: &str, key: &EntityKey) {
        let Some(entry) = self.image_lookup.get_mut(address) else {
            return;
        };

        entry.sources.retain(|(owner, _)| owner != key);
        if entry.sources.is_empty() {
            self.image_lookup.remove(address);
        }
    }

    /// Drops any record that would collide with the incoming id or path.
    fn validate_and_cleanup_paths(
        &mut self,
        media_type: &str,
        entity_dir_canon: &Path,
        id: &str,
    ) -> anyhow::Result<()> {
        let existing_path = self.types.get(media_type).and_then(|index| {
            index
                .id_to_uid
                .get(id)
                .and_then(|uid| index.entities.get(uid))
                .map(|record| record.path.clone())
        });

        if let Some(existing_path) = existing_path
            && existing_path != entity_dir_canon
        {
            if existing_path.exists() {
                anyhow::bail!(
                    "Duplicate media id '{id}' for '{media_type}': defined in both {} and {}",
                    existing_path.display(),
                    entity_dir_canon.display()
                );
            }
            self.remove_entity_by_type_and_path(media_type, &existing_path);
        }

        let old_id = self.types.get(media_type).and_then(|index| {
            index
                .path_to_uid
                .get(entity_dir_canon)
                .and_then(|uid| index.entities.get(uid))
                .map(|record| record.id.clone())
        });
        if let Some(old_id) = old_id
            && old_id != id
        {
            self.remove_entity_by_id(media_type, &old_id);
        }

        self.remove_entity_by_id(media_type, id);

        Ok(())
    }

    /// Inserts or replaces one entity plus its playable and image lookups.
    ///
    /// `images` is keyed by rendered address; `entity.image_namespaces` keeps the
    /// namespace-to-address mapping so a namespace wipe can remove its addresses.
    pub fn upsert_entity(
        &mut self,
        entity: EntityRecord,
        playable_items: Vec<PlayableLookupItem>,
        images: Vec<ImageUpsert>,
        eval_res: EvaluatedEntity,
    ) -> anyhow::Result<()> {
        let media_type = entity.media_type.clone();
        self.validate_and_cleanup_paths(&media_type, &entity.path, &entity.id)?;

        let uid = self.next_uid;
        self.next_uid += 1;

        for item in playable_items {
            let owners = self.playable_lookup.entry(item.path.clone()).or_default();
            let same_owner = owners.iter_mut().find(|owner| {
                owner.media_type == item.media_type && owner.media_id == item.media_id
            });
            match same_owner {
                Some(owner) => *owner = item,
                None => owners.push(item),
            }
        }

        let key = EntityKey {
            media_type: media_type.clone(),
            dir: entity.path.clone(),
        };
        // The address digests the rendering spec, so an address that already
        // exists was rendered with the same parameters; only its owners grow.
        for image in images {
            let entry = self.image_lookup.entry(image.address).or_insert_with(|| {
                CachedImageLookup {
                    spec: image.spec,
                    sources: Vec::new(),
                }
            });

            match entry.sources.iter_mut().find(|(owner, _)| *owner == key) {
                Some(slot) => slot.1 = image.source,
                None => entry.sources.push((key.clone(), image.source)),
            }
        }

        let index = self
            .types
            .entry(media_type.clone())
            .or_insert_with(|| TypeIndex {
                media_type: media_type.clone(),
                ..TypeIndex::default()
            });
        index.id_to_uid.insert(entity.id.clone(), uid);
        index.path_to_uid.insert(entity.path.clone(), uid);
        index.evaluated_logic.insert(uid, eval_res);
        index.entities.insert(uid, entity);

        Ok(())
    }

    #[must_use]
    pub fn entity_record(&self, media_type: &str, id: &str) -> Option<&EntityRecord> {
        let index = self.types.get(media_type)?;
        let uid = index.id_to_uid.get(id)?;
        index.entities.get(uid)
    }

    #[must_use]
    pub fn entity_id_by_path(&self, media_type: &str, path: &Path) -> Option<&str> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let index = self.types.get(media_type)?;
        let uid = index.path_to_uid.get(&canon)?;
        index.entities.get(uid).map(|r| r.id.as_str())
    }

    #[must_use]
    pub fn entity_dict(&self, media_type: &str, id: &str) -> Option<&RawValue> {
        self.entity_record(media_type, id).map(|r| &*r.dict_raw)
    }

    #[must_use]
    pub fn entity_json(&self, media_type: &str, id: &str) -> Option<Arc<str>> {
        let record = self.entity_record(media_type, id)?;
        Some(Arc::clone(&record.raw_json))
    }
}
