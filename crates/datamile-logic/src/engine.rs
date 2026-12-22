use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_lock::{EntityKey, Step, Steps};
use roaring::RoaringBitmap;
use serde::Serialize;
use serde_json::value::RawValue;

use crate::{BytecodeChunk, EntityChunks, LogicManifest, SortKey};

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
    /// The Lua bytecode chunks this Entity owns in the index.
    pub chunks: EntityChunks,
}

/// One entity's logic hook results, already typed.
///
/// The caches are built from these fields, so a hook result never travels as a
/// JSON map. A filter appears only when its hook returned `true`.
#[derive(Clone, Debug, Default)]
pub struct EvaluatedEntity {
    pub filters: BTreeSet<String>,
    /// The bucket names each grouper returned, in the order the hook gave them.
    pub groupers: HashMap<String, Vec<String>>,
    pub orders: HashMap<String, SortKey>,
}

/// One entity's stored input for a logic evaluation pass.
///
/// `media_type` and `read_chunks` are refcount clones of values the index
/// already holds, so reading these inputs does no JSON work. `uid` keys the
/// result that [`LogicEngine::apply_evaluations`] receives.
#[derive(Clone, Debug)]
pub struct EvaluationInput {
    pub uid: u32,
    pub media_type: Arc<str>,
    pub read_chunks: Arc<BTreeMap<String, BytecodeChunk>>,
}

/// One Entity's missing read chunks for a new manifest.
///
/// The caller builds exactly these chunks, then hands them back to
/// [`LogicEngine::sync_read_chunks`]. `reads` maps each missing read locator
/// text to the steps inside the Entity.
#[derive(Clone, Debug)]
pub struct ReadChunkJob {
    pub uid: u32,
    pub media_type: String,
    pub raw_json: Arc<str>,
    pub reads: BTreeMap<String, Steps>,
}

/// The one entity index across every media type.
///
/// Every cache stores uids from the same uid space `U`. A media type only
/// scopes reads and query results, so a unit can cover several media types at
/// once.
#[derive(Clone)]
pub struct LogicEngine {
    pub(crate) config_path: PathBuf,
    pub manifest: LogicManifest,
    pub(crate) declared_media: BTreeSet<String>,
    pub(crate) entities: HashMap<u32, EntityRecord>,
    pub(crate) id_to_uid: HashMap<(String, String), u32>,
    pub(crate) path_to_uid: HashMap<EntityKey, u32>,
    pub(crate) evaluated_logic: HashMap<u32, EvaluatedEntity>,
    pub(crate) identity_order: Vec<u32>,
    pub(crate) identity_rank: Vec<u32>,
    pub(crate) media_bitmaps: HashMap<String, RoaringBitmap>,
    pub(crate) filters_cache: HashMap<String, RoaringBitmap>,
    pub(crate) groupers_cache: HashMap<String, HashMap<String, RoaringBitmap>>,
    pub(crate) orders_cache: HashMap<String, Vec<u32>>,
    pub(crate) order_sets_cache: HashMap<String, RoaringBitmap>,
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
            declared_media: BTreeSet::new(),
            entities: HashMap::new(),
            id_to_uid: HashMap::new(),
            path_to_uid: HashMap::new(),
            evaluated_logic: HashMap::new(),
            identity_order: Vec::new(),
            identity_rank: Vec::new(),
            media_bitmaps: HashMap::new(),
            filters_cache: HashMap::new(),
            groupers_cache: HashMap::new(),
            orders_cache: HashMap::new(),
            order_sets_cache: HashMap::new(),
            image_lookup: HashMap::new(),
            path_owners: HashMap::new(),
            next_uid: 1,
        }
    }

    /// Records the media types the configuration declares.
    pub fn set_declared_media(&mut self, media_types: &[String]) {
        self.declared_media = media_types.iter().cloned().collect();
    }

    /// Whether the configuration declares `media`.
    #[must_use]
    pub(crate) fn media_type_is_declared(&self, media: &str) -> bool {
        self.declared_media.contains(media)
    }

    /// Every indexed entity's stored input for one evaluation pass.
    ///
    /// The caller evaluates these outside the engine, then hands the typed
    /// results back with [`Self::apply_evaluations`]. Nothing here parses JSON
    /// or touches the Lua VM.
    #[must_use]
    pub fn evaluation_inputs(&self) -> Vec<EvaluationInput> {
        let mut inputs = Vec::with_capacity(self.entity_count());

        for (&uid, record) in &self.entities {
            inputs.push(EvaluationInput {
                uid,
                media_type: Arc::from(record.media_type.as_str()),
                read_chunks: Arc::clone(&record.chunks.reads),
            });
        }

        inputs
    }

    /// Lists the read chunks each Entity misses for `manifest`.
    ///
    /// A read set that did not change produces no jobs, so a reload that only
    /// edits hook bodies rebuilds no chunk.
    pub fn read_chunk_gaps(
        &self,
        manifest: &LogicManifest,
    ) -> anyhow::Result<Vec<ReadChunkJob>> {
        let locators = manifest.read_locators()?;
        let mut jobs = Vec::new();

        for (&uid, record) in &self.entities {
            let Some(required) = locators.get(&record.media_type) else {
                continue;
            };
            let missing: BTreeMap<String, Steps> = required
                .iter()
                .filter(|(read, _)| !record.chunks.reads.contains_key(*read))
                .map(|(read, steps)| (read.clone(), steps.clone()))
                .collect();

            if !missing.is_empty() {
                jobs.push(ReadChunkJob {
                    uid,
                    media_type: record.media_type.clone(),
                    raw_json: Arc::clone(&record.raw_json),
                    reads: missing,
                });
            }
        }

        jobs.sort_by_key(|job| job.uid);
        Ok(jobs)
    }

    /// Replaces every Entity's read chunks with the set `manifest` requires.
    ///
    /// Existing chunks stay when their read is still required, `built` supplies
    /// the newly required reads, and removed reads are dropped. A missing chunk
    /// is an error, so a reload cannot evaluate an Entity with half a read set.
    pub fn sync_read_chunks(
        &mut self,
        manifest: &LogicManifest,
        built: &HashMap<u32, BTreeMap<String, BytecodeChunk>>,
    ) -> anyhow::Result<()> {
        let locators = manifest.read_locators()?;

        for (&uid, record) in &mut self.entities {
            let existing = Arc::clone(&record.chunks.reads);
            let required = locators.get(&record.media_type);
            let same_keys = match required {
                Some(required) => {
                    existing.len() == required.len()
                        && existing.keys().eq(required.keys())
                }
                None => existing.is_empty(),
            };
            if same_keys {
                continue;
            }

            let mut next = BTreeMap::new();
            if let Some(required) = required {
                let built_for_uid = built.get(&uid);
                for read in required.keys() {
                    let chunk = existing
                        .get(read)
                        .or_else(|| built_for_uid.and_then(|map| map.get(read)));
                    let Some(chunk) = chunk else {
                        anyhow::bail!(
                            "missing read chunk '{read}' for {} '{}'",
                            record.media_type,
                            record.id
                        );
                    };
                    next.insert(read.clone(), chunk.clone());
                }
            }

            record.chunks.reads = Arc::new(next);
        }

        Ok(())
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
        let mut evaluated = HashMap::with_capacity(self.entities.len());
        for &uid in self.entities.keys() {
            if let Some(result) = results.remove(&uid) {
                evaluated.insert(uid, result);
            }
        }
        self.evaluated_logic = evaluated;

        self.config_path = config_path.to_path_buf();
        self.manifest = manifest;
        self.build_cache();
    }

    pub fn clear(&mut self) {
        self.entities.clear();
        self.id_to_uid.clear();
        self.path_to_uid.clear();
        self.evaluated_logic.clear();
        self.identity_order.clear();
        self.identity_rank.clear();
        self.media_bitmaps.clear();
        self.filters_cache.clear();
        self.groupers_cache.clear();
        self.orders_cache.clear();
        self.order_sets_cache.clear();
        self.image_lookup.clear();
        self.path_owners.clear();
        self.next_uid = 1;
    }

    /// The observed group names of every declared Grouper, in natural order.
    #[must_use]
    pub fn observed_groups(&self) -> HashMap<String, Vec<String>> {
        let mut observed: HashMap<String, Vec<String>> = self
            .manifest
            .groupers
            .keys()
            .map(|name| (name.clone(), Vec::new()))
            .collect();

        for eval in self.evaluated_logic.values() {
            for (grouper_id, names) in &eval.groupers {
                let Some(entry) = observed.get_mut(grouper_id) else {
                    continue;
                };
                for name in names {
                    if !name.is_empty() {
                        entry.push(name.clone());
                    }
                }
            }
        }

        for names in observed.values_mut() {
            names.sort_by(|a, b| alphanumeric_sort::compare_str(a, b));
            names.dedup();
        }

        observed
    }

    /// Stores the ordered group list of each Grouper on the manifest.
    ///
    /// Returns true when at least one list changed, so the caller can tell
    /// clients to reload the logic wire.
    pub fn set_grouper_groups(&mut self, ordered: HashMap<String, Vec<String>>) -> bool {
        let mut changed = false;
        for (name, groups) in ordered {
            let Some(def) = self.manifest.groupers.get_mut(&name) else {
                continue;
            };
            if def.groups != groups {
                def.groups = groups;
                changed = true;
            }
        }

        changed
    }

    #[must_use]
    pub fn media_types(&self) -> Vec<(String, usize)> {
        let mut types: Vec<(String, usize)> = self
            .media_bitmaps
            .iter()
            .map(|(media_type, bitmap)| (media_type.clone(), bitmap.len() as usize))
            .collect();
        types.sort();
        types
    }

    /// Every entity across every media type, for whole-library payloads.
    pub fn all_entities(&self) -> impl Iterator<Item = &EntityRecord> {
        self.entities.values()
    }

    /// Every indexed entity as its key.
    ///
    /// A watcher compares changed paths against these keys instead of holding
    /// the whole index, so this is the only shape it needs.
    #[must_use]
    pub fn entity_keys(&self) -> std::collections::BTreeSet<EntityKey> {
        self.all_entities()
            .map(|record| entity_key(&record.media_type, &record.path))
            .collect()
    }

    #[must_use]
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn remove_entity_by_type_and_path(
        &mut self,
        media_type: &str,
        path: &Path,
    ) -> Option<String> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let key = entity_key(media_type, &canon);
        let uid = *self.path_to_uid.get(&key)?;
        let id = self.entities.get(&uid)?.id.clone();

        self.remove_entity_by_id(media_type, &id);
        Some(id)
    }

    pub(crate) fn remove_entity_by_id(&mut self, media_type: &str, id: &str) {
        let key = (media_type.to_string(), id.to_string());
        let Some(uid) = self.id_to_uid.remove(&key) else {
            return;
        };

        self.evaluated_logic.remove(&uid);

        if let Some(record) = self.entities.remove(&uid) {
            let key = entity_key(media_type, &record.path);
            self.path_to_uid.remove(&key);
            self.clear_uid_from_caches(uid, media_type);

            for location in &record.locations {
                self.forget_path_owner(&location.path, media_type, &record.id);
            }

            for (_, addr) in &record.image_namespaces {
                self.forget_image_owner(addr, &key);
            }
        }
    }

    /// Clears one removed uid from every bitmap and sequence cache.
    fn clear_uid_from_caches(&mut self, uid: u32, media_type: &str) {
        if let Some(bitmap) = self.media_bitmaps.get_mut(media_type) {
            bitmap.remove(uid);
        }
        for bitmap in self.filters_cache.values_mut() {
            bitmap.remove(uid);
        }
        for groups in self.groupers_cache.values_mut() {
            for bitmap in groups.values_mut() {
                bitmap.remove(uid);
            }
        }
        for bitmap in self.order_sets_cache.values_mut() {
            bitmap.remove(uid);
        }
        for uids in self.orders_cache.values_mut() {
            uids.retain(|item| *item != uid);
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
        let existing_path = self
            .id_to_uid
            .get(&(media_type.to_string(), id.to_string()))
            .and_then(|uid| self.entities.get(uid))
            .map(|record| record.path.clone());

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

        let old_id = self
            .path_to_uid
            .get(&entity_key(media_type, entity_dir_canon))
            .and_then(|uid| self.entities.get(uid))
            .map(|record| record.id.clone());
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

        let key = entity_key(&media_type, &entity.path);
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

        self.id_to_uid
            .insert((media_type.clone(), entity.id.clone()), uid);
        self.path_to_uid.insert(key, uid);
        self.evaluated_logic.insert(uid, eval_res);
        self.entities.insert(uid, entity);
        self.media_bitmaps
            .entry(media_type)
            .or_default()
            .insert(uid);

        Ok(())
    }

    #[must_use]
    pub fn entity_record(&self, media_type: &str, id: &str) -> Option<&EntityRecord> {
        let uid = *self
            .id_to_uid
            .get(&(media_type.to_string(), id.to_string()))?;
        self.entities.get(&uid)
    }

    #[must_use]
    pub fn entity_id_by_path(&self, media_type: &str, path: &Path) -> Option<&str> {
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let key = entity_key(media_type, &canon);
        let uid = *self.path_to_uid.get(&key)?;
        self.entities.get(&uid).map(|r| r.id.as_str())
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

/// Builds the entity key for one media type and entity path.
fn entity_key(media_type: &str, path: &Path) -> EntityKey {
    EntityKey {
        media_type: media_type.to_string(),
        dir: path.to_path_buf(),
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
