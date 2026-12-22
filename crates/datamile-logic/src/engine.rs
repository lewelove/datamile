use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_lock::{EntityKey, Step, Steps};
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

/// One non-virtual Location inside an entity: its canonical path and the
/// steps from the entity root to the owning Node. The entity root has no
/// steps. `is_file` tells the old playback routes which locations are files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocationOwner {
    pub path: PathBuf,
    pub steps: Steps,
    pub is_file: bool,
}

/// One owner of a canonical path: the target identity and the steps to the
/// owning Entity or Node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OwnerTarget {
    pub media: String,
    pub id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Steps,
}

/// Two Targets in one media type claim the same canonical path.
#[derive(Debug)]
pub struct PathConflict {
    pub media: String,
    pub path: PathBuf,
    pub existing: String,
    pub candidate: String,
}

impl std::fmt::Display for PathConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "media type '{}' path '{}' is owned by {} and {}",
            self.media,
            self.path.display(),
            self.existing,
            self.candidate
        )
    }
}

impl std::error::Error for PathConflict {}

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
    pub locations: Vec<LocationOwner>,
    pub image_namespaces: Vec<(String, String)>,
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
#[derive(Clone, Default)]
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

#[derive(Clone)]
pub struct LogicEngine {
    pub(crate) config_path: PathBuf,
    pub manifest: LogicManifest,
    pub(crate) types: HashMap<String, TypeIndex>,
    pub image_lookup: HashMap<String, CachedImageLookup>,
    /// Every owner of one canonical path, sorted by media type, id and steps.
    pub path_owners: HashMap<PathBuf, Vec<OwnerTarget>>,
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
            path_owners: HashMap::new(),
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
        self.path_owners.clear();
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

            for location in &record.locations {
                self.forget_path_owner(&location.path, media_type, &record.id);
            }

            for (_, addr) in &record.image_namespaces {
                self.forget_image_owner(addr, &key);
            }
        }
    }

    /// Drops one entity's ownership of a canonical path, keeping other owners.
    fn forget_path_owner(&mut self, path: &Path, media_type: &str, id: &str) {
        let Some(owners) = self.path_owners.get_mut(path) else {
            return;
        };

        owners.retain(|owner| !(owner.media == media_type && owner.id == id));
        if owners.is_empty() {
            self.path_owners.remove(path);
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

    /// Rejects a path already owned in the same media type by another Target.
    ///
    /// The entity being replaced is ignored, so a re-ingest of the same entity
    /// is not a duplicate. This must run before `validate_and_cleanup_paths`,
    /// which removes the old record: once it is gone, its owners are gone too
    /// and the check cannot tell a replacement from a conflict. A failure here
    /// leaves the engine unchanged.
    fn check_locations(&self, entity: &EntityRecord) -> anyhow::Result<()> {
        let media = entity.media_type.as_str();
        let same_dir_id = self
            .entity_id_by_path(media, &entity.path)
            .map(str::to_string);
        let replaced = |owner: &OwnerTarget| {
            owner.media == media
                && (owner.id == entity.id
                    || same_dir_id.as_deref() == Some(owner.id.as_str()))
        };

        for (index, location) in entity.locations.iter().enumerate() {
            let candidate = OwnerTarget {
                media: media.to_string(),
                id: entity.id.clone(),
                steps: location.steps.clone(),
            };
            if let Some(previous) = entity.locations[..index]
                .iter()
                .find(|other| other.path == location.path)
            {
                let previous = OwnerTarget {
                    media: media.to_string(),
                    id: entity.id.clone(),
                    steps: previous.steps.clone(),
                };
                return Err(location_conflict(media, location, &previous, &candidate));
            }
            if let Some(owners) = self.path_owners.get(&location.path)
                && let Some(existing) = owners
                    .iter()
                    .find(|owner| owner.media == media && !replaced(owner))
            {
                return Err(location_conflict(media, location, existing, &candidate));
            }
        }

        Ok(())
    }

    /// Inserts or replaces one entity plus its owner and image lookups.
    ///
    /// `images` is keyed by rendered address; `entity.image_namespaces` keeps the
    /// namespace-to-address mapping so a namespace wipe can remove its addresses.
    /// `check_locations` runs before the old record is removed, so a path
    /// conflict leaves the previous entity in place.
    pub fn upsert_entity(
        &mut self,
        entity: EntityRecord,
        images: Vec<ImageUpsert>,
        eval_res: EvaluatedEntity,
    ) -> anyhow::Result<()> {
        let media_type = entity.media_type.clone();
        self.check_locations(&entity)?;
        self.validate_and_cleanup_paths(&media_type, &entity.path, &entity.id)?;

        let uid = self.next_uid;
        self.next_uid += 1;

        for location in &entity.locations {
            let owners = self.path_owners.entry(location.path.clone()).or_default();
            owners.push(OwnerTarget {
                media: media_type.clone(),
                id: entity.id.clone(),
                steps: location.steps.clone(),
            });
            owners.sort_by(|a, b| {
                a.media
                    .cmp(&b.media)
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| a.steps.cmp(&b.steps))
            });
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

/// One path conflict as an error that names the media type, the path and both
/// Targets.
fn location_conflict(
    media: &str,
    location: &LocationOwner,
    existing: &OwnerTarget,
    candidate: &OwnerTarget,
) -> anyhow::Error {
    anyhow::Error::new(PathConflict {
        media: media.to_string(),
        path: location.path.clone(),
        existing: describe_owner(existing),
        candidate: describe_owner(candidate),
    })
}

/// One owner as error text: the media type, the id and the steps.
fn describe_owner(owner: &OwnerTarget) -> String {
    let steps: Vec<String> = owner
        .steps
        .iter()
        .map(|step| match step {
            Step::Key(key) => key.clone(),
            Step::Index(index) => index.to_string(),
        })
        .collect();

    if steps.is_empty() {
        format!("{} '{}'", owner.media, owner.id)
    } else {
        format!(
            "{} '{}' steps [{}]",
            owner.media,
            owner.id,
            steps.join(", ")
        )
    }
}
