//! The daemon's shared state and the domain operations that own its locks.
//!
//! The handles that already own their internals (`mpd`, `shutdown`, `images`,
//! `actor`, `events`, `media`, `update_queue`) are visible inside the crate, so
//! a handler calls them direct instead of through a forwarder. Every raw lock
//! (`RwLock`, `Mutex`) stays private: the domain operations below are the only
//! way to read the values behind them, so a caller cannot hold two locks in an
//! order this type does not expect.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{
    ActionMap, ActionTarget, ActionTargets, ConfigSnapshot, ForceMode, MediaEngine,
    ParsedEntity, PassOutcome, UpdateScope, UpdateSink,
};
use datamile_lock::{EntityKey, LockFile, TargetKey};
use datamile_logic::{
    CachedImageLookup, EntityRecord, GrouperBucket, LogicEngine, LogicManifest,
    OwnerTarget, PresetDef, SortOrder, ViewError, ViewParams,
    ViewRequest as ViewQueryRequest, ViewResponse, single_media,
};
use datamile_mpd::MpdEngine;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast, watch};

use crate::api::websocket::{
    DEFAULT_LIBRARY, DEFAULT_SORT, GroupRequest, ShelfRequest, ViewRequest,
};
use crate::lua_actor::LuaActor;
use crate::update::{
    IngestResult, UpdateOutcome, UpdateQueue, UpdateRequest, run_scope_update,
    scope_for_request,
};
use crate::{AllowList, Startup};

/// Why one action target could not resolve.
#[derive(Debug)]
pub(crate) enum ActionTargetError {
    UnknownMedia(String),
    MissingEntity {
        media: String,
        id: String,
    },
    CorruptLock {
        media: String,
        id: String,
        message: String,
    },
    InvalidPath(String),
    Task(String),
}

pub enum ImageClaim {
    Claimed(ImageTaskGuard),
    /// Fires `true` when the current owner finishes, successfully or not.
    InFlight(watch::Receiver<bool>),
}

/// One in-flight image task per path, plus a signal for whoever waits on it.
#[derive(Default)]
pub struct ImageTaskRegistry {
    tasks: Mutex<HashMap<PathBuf, watch::Sender<bool>>>,
}

pub struct ImageTaskGuard {
    path: PathBuf,
    tx: watch::Sender<bool>,
    registry: Arc<ImageTaskRegistry>,
}

impl ImageTaskRegistry {
    /// Returns `None` only if the task map is poisoned.
    #[must_use]
    pub(crate) fn claim(self: &Arc<Self>, path: PathBuf) -> Option<ImageClaim> {
        let Ok(mut tasks) = self.tasks.lock() else {
            return None;
        };

        if let Some(tx) = tasks.get(&path) {
            return Some(ImageClaim::InFlight(tx.subscribe()));
        }

        let (tx, _rx) = watch::channel(false);
        tasks.insert(path.clone(), tx.clone());

        Some(ImageClaim::Claimed(ImageTaskGuard {
            path,
            tx,
            registry: Arc::clone(self),
        }))
    }
}

impl Drop for ImageTaskGuard {
    fn drop(&mut self) {
        if let Ok(mut tasks) = self.registry.tasks.lock() {
            tasks.remove(&self.path);
        }
        // Wake waiters even when the render failed: they re-check the file.
        let _ = self.tx.send(true);
    }
}

/// How many derivative renders may run at once.
///
/// This is the same budget the update pass uses for compiling, so a burst of
/// image requests cannot starve a compile or the other way round. The count is
/// read once, when the daemon starts: a config reload that changes
/// `compiler.jobs` leaves the render budget as it was. A loaded config always
/// names a runnable count, so this never needs a floor of its own. A machine
/// that cannot report its thread count gets one render slot, which is the only
/// count it is known to run.
fn render_slots(config: &ConfigSnapshot) -> usize {
    config
        .state
        .compiler_jobs()
        .unwrap_or_else(datamile_domain::available_threads)
}

/// The stop signal the server loop waits on.
///
/// A config reload that changes the bound address cannot move a listening
/// socket. It asks the server to stop instead of killing the process, so the
/// instance lock is released and `datamile server` exits with `Ok(())`. The
/// next start binds the new address.
#[derive(Clone)]
pub struct ShutdownSignal {
    requested: Arc<watch::Sender<bool>>,
}

impl Default for ShutdownSignal {
    fn default() -> Self {
        let (requested, _) = watch::channel(false);
        Self {
            requested: Arc::new(requested),
        }
    }
}

impl ShutdownSignal {
    /// Asks every waiter to stop.
    ///
    /// A `watch` channel stores the request, so a stop asked for before anyone
    /// waits still reaches the next waiter. `Notify::notify_one` would wake
    /// only one of the watcher and the serve loop, which hangs the other.
    pub fn request(&self) {
        self.requested.send_replace(true);
    }

    /// A receiver another task can select on, for example the MPD actor.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.requested.subscribe()
    }

    /// Resolves once [`Self::request`] has been called, now or earlier.
    pub async fn wait(&self) {
        let mut receiver = self.requested.subscribe();
        while !*receiver.borrow_and_update() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Everything the first `/ws` frame carries, read from one consistent index.
pub(crate) struct InitSnapshot {
    pub(crate) media: BTreeMap<String, BTreeMap<String, Box<RawValue>>>,
    pub(crate) manifest: LogicManifest,
    pub(crate) shelves: Map<String, Value>,
    pub(crate) actions: ActionMap,
    pub(crate) ui_state: Value,
}

/// The result of rebuilding the index from the lock files on disk.
pub(crate) struct Rescan {
    pub(crate) count: usize,
    pub(crate) manifest: LogicManifest,
}

/// The directories the external dependencies add to the watch set.
pub(crate) struct WatchDirs {
    pub(crate) recursive: Vec<PathBuf>,
    pub(crate) non_recursive: Vec<PathBuf>,
}

pub struct ServerState {
    logic: Arc<RwLock<LogicEngine>>,
    /// The one config snapshot. A reload replaces the whole value, so a reader
    /// never sees half of the old config next to half of the new one.
    config: RwLock<Arc<ConfigSnapshot>>,
    ui: RwLock<Value>,
    /// The `Host`/`Origin` allowlist the guard and the CORS policy read.
    allow: std::sync::RwLock<AllowList>,
    /// Last file reported by MPD, used to resolve `playing` action targets.
    playing: RwLock<String>,
    /// Why the last config reload failed, if it did. `/api/identity` reports it
    /// so a CLI refuses to delegate to a daemon with a stale config.
    last_reload_error: RwLock<Option<String>>,
    /// One broadcast channel for every `/ws` client.
    pub(crate) events: broadcast::Sender<String>,
    /// The MPD command sink. Its actor owns the connection and reconnects.
    pub(crate) mpd: MpdEngine,
    /// One in-flight image task per path.
    pub(crate) images: Arc<ImageTaskRegistry>,
    /// Bounds how many derivative renders run at once. A cold burst of image
    /// requests must not occupy every blocking thread, because the update pass
    /// renders images too.
    image_renders: Arc<Semaphore>,
    /// The stop signal the serve loop, the watcher and the MPD bridge share.
    pub(crate) shutdown: ShutdownSignal,
    /// The concrete media engine. The server owns every broadcast and every
    /// state write around it.
    pub(crate) media: Arc<MediaEngine>,
    /// The one thread that owns the Lua VM.
    pub(crate) actor: LuaActor,
    /// One pass at a time; a request that arrives during a pass waits here.
    pub(crate) update_queue: UpdateQueue,
    /// What a logic pass costs on this machine, measured across passes. It
    /// decides between the actor's warm VM and a pool of worker VMs.
    logic_cost: Arc<PoolCost>,
}

impl ServerState {
    /// Builds the state from the startup result and the three runtime handles.
    pub(crate) fn new(
        startup: Startup,
        actor: LuaActor,
        media: Arc<MediaEngine>,
        mpd: MpdEngine,
        shutdown: ShutdownSignal,
        logic_cost: Arc<PoolCost>,
    ) -> Self {
        let Startup {
            logic,
            snapshot,
            ui_state,
        } = startup;
        let render_jobs = render_slots(&snapshot);
        let config = Arc::new(snapshot);
        let allow = std::sync::RwLock::new(AllowList::from_config(
            &config.server.host,
            &config.server.allowed_origins,
        ));
        let (events, _) = broadcast::channel(1024);

        Self {
            logic: Arc::new(RwLock::new(logic)),
            config: RwLock::new(config),
            ui: RwLock::new(ui_state),
            allow,
            playing: RwLock::new(String::new()),
            last_reload_error: RwLock::new(None),
            events,
            mpd,
            images: Arc::new(ImageTaskRegistry::default()),
            image_renders: Arc::new(Semaphore::new(render_jobs)),
            shutdown,
            media,
            actor,
            update_queue: UpdateQueue::default(),
            logic_cost,
        }
    }

    /// The whole config snapshot. A reload swaps it in one step, so a caller
    /// that keeps this value reads a consistent config even while a reload
    /// runs.
    pub(crate) async fn config_snapshot(&self) -> Arc<ConfigSnapshot> {
        Arc::clone(&*self.config.read().await)
    }

    /// The `server.host` and `server.port` the daemon binds.
    pub(crate) async fn bind_address(&self) -> (String, u16) {
        let config = self.config.read().await;

        (config.server.host.clone(), config.server.port)
    }

    /// Re-reads `init.lua`, swaps the Lua VM and the config snapshot, then
    /// tells every client the new manifest.
    ///
    /// A failed configuration load keeps the old config and VM, and is remembered for
    /// `GET /api/identity`, so a CLI refuses to delegate to a daemon that
    /// serves a config the disk no longer has.
    pub(crate) async fn reload_config(&self) -> Result<Arc<ConfigSnapshot>> {
        match self.reload_snapshot().await {
            Ok(snapshot) => {
                let manifest = self.logic.read().await.manifest.clone();
                let actions = snapshot.actions.clone();
                self.replace_config(Arc::clone(&snapshot)).await;
                self.broadcast(&logic_update_payload(&manifest, &actions));

                Ok(snapshot)
            }
            Err(error) => {
                *self.last_reload_error.write().await = Some(format!("{error:?}"));
                Err(error)
            }
        }
    }

    async fn reload_snapshot(&self) -> Result<Arc<ConfigSnapshot>> {
        let actor = self.actor.clone();
        let logic = Arc::clone(&self.logic);
        let cost = Arc::clone(&self.logic_cost);

        tokio::task::spawn_blocking(move || {
            let snapshot = crate::evaluate::reload_and_record_boot(&actor, &cost)?;

            let mut current = logic.blocking_write();
            let mut next = current.clone();
            next.set_declared_media(snapshot.state.media_types());
            let inputs = next.evaluation_inputs();
            let requests = crate::evaluate::requests_from_inputs(&inputs);
            let evaluations = crate::evaluate::evaluate_requests(
                &actor,
                &snapshot.state.config_path,
                snapshot.state.compiler_jobs(),
                requests,
                &cost,
            )?;
            let results = inputs
                .into_iter()
                .zip(evaluations)
                .map(|(input, evaluation)| (input.uid, evaluation))
                .collect();

            next.apply_evaluations(
                &snapshot.state.config_path,
                snapshot.manifest.clone(),
                results,
            );
            actor.apply_grouper_groups(&mut next)?;
            *current = next;

            Ok::<_, anyhow::Error>(Arc::new(snapshot))
        })
        .await
        .context("config reload task panicked")?
    }

    /// Swaps the config and rebuilds the allowlist from it.
    async fn replace_config(&self, snapshot: Arc<ConfigSnapshot>) {
        *self.allow.write().expect("allowlist lock poisoned") = AllowList::from_config(
            &snapshot.server.host,
            &snapshot.server.allowed_origins,
        );
        *self.config.write().await = snapshot;
        *self.last_reload_error.write().await = None;
    }

    /// Why the last config reload failed, as `/api/identity` reports it.
    pub(crate) async fn reload_error(&self) -> Option<String> {
        self.last_reload_error.read().await.clone()
    }

    /// Whether a request's `Host` or `Origin` header is allowed.
    ///
    /// A poisoned allowlist must stop the process instead of guessing, so this
    /// panics rather than answering with a stale list.
    pub(crate) fn request_denied(
        &self,
        headers: &axum::http::HeaderMap,
    ) -> Option<String> {
        let allow = self.allow_guard();

        crate::check_request(&allow, headers).err()
    }

    /// Whether a CORS `Origin` header is allowed.
    pub(crate) fn origin_allowed(&self, origin: &axum::http::HeaderValue) -> bool {
        self.allow_guard().origin_allowed(origin)
    }

    fn allow_guard(&self) -> std::sync::RwLockReadGuard<'_, AllowList> {
        self.allow.read().expect("allowlist lock poisoned")
    }

    /// Merges one `/api/state` object into the UI state and writes it to
    /// `state.json`.
    ///
    /// The caller checks that the request body is a JSON object. A stored state
    /// that is not an object cannot be merged, so it is reported instead of
    /// replaced.
    pub(crate) async fn save_ui_state(&self, payload: &Map<String, Value>) -> Result<()> {
        let data = {
            let mut ui = self.ui.write().await;
            let Some(current) = ui.as_object_mut() else {
                return Err(anyhow!("the saved UI state is not a JSON object"));
            };

            for (key, value) in payload {
                current.insert(key.clone(), value.clone());
            }

            serde_json::to_string_pretty(&*ui)?
        };

        let state_file = self.config.read().await.state_root.join("state.json");
        tokio::fs::write(state_file, data).await?;

        Ok(())
    }

    /// Sends one event to every connected `/ws` client.
    pub(crate) fn broadcast(&self, payload: &Value) {
        // A JSON value always serializes, and no subscribers is not an error.
        let _ = self.events.send(payload.to_string());
    }

    /// The file MPD reported last, as `GET /api/playback/current` returns it.
    pub(crate) async fn playing_file(&self) -> String {
        self.playing.read().await.clone()
    }

    /// Remembers the file MPD is playing.
    ///
    /// An empty report means MPD stopped, so it keeps the last file instead of
    /// erasing it.
    pub(crate) async fn set_playing_file(&self, file: String) {
        if file.is_empty() {
            return;
        }

        *self.playing.write().await = file;
    }

    /// The indexed item count of every media type.
    pub(crate) async fn media_type_counts(&self) -> BTreeMap<String, usize> {
        self.logic.read().await.media_types().into_iter().collect()
    }

    /// The entities of `media_type` whose id or library matches `query`.
    pub(crate) async fn media_records(
        &self,
        media_type: &str,
        query: &str,
    ) -> Vec<EntityRecord> {
        let logic = self.logic.read().await;

        logic
            .find_ids(media_type, query)
            .into_iter()
            .filter_map(|id| logic.entity_record(media_type, &id).cloned())
            .collect()
    }

    /// The raw lock JSON stored for one entity, already the response body.
    pub(crate) async fn entity_json(
        &self,
        media_type: &str,
        id: &str,
    ) -> Option<Arc<str>> {
        self.logic.read().await.entity_json(media_type, id)
    }

    /// The index key of one entity.
    pub(crate) async fn entity_key(
        &self,
        media_type: &str,
        id: &str,
    ) -> Option<EntityKey> {
        let logic = self.logic.read().await;

        logic.entity_record(media_type, id).map(|record| EntityKey {
            media_type: record.media_type.clone(),
            dir: record.path.clone(),
        })
    }

    /// Every playable URI one entity owns, in node order. Derived from the
    /// entity's file locations so the index stores no playable URI list.
    pub(crate) async fn playable_uris(
        &self,
        media_type: &str,
        id: &str,
    ) -> Result<Vec<String>> {
        let base = self.media.state()?.mpd_base();
        let logic = self.logic.read().await;

        let Some(record) = logic.entity_record(media_type, id) else {
            return Ok(Vec::new());
        };

        Ok(record
            .locations
            .iter()
            .filter(|location| location.is_file)
            .map(|location| {
                base.as_deref()
                    .and_then(|base| location.path.strip_prefix(base).ok())
                    .unwrap_or(&location.path)
                    .to_string_lossy()
                    .to_string()
            })
            .collect())
    }

    /// The image lookup item one address points at.
    pub(crate) async fn image_lookup(&self, address: &str) -> Option<CachedImageLookup> {
        self.logic.read().await.image_lookup.get(address).cloned()
    }

    /// Claims one slot of the image render budget for one derivative.
    ///
    /// The semaphore is never closed, so a waiter always ends up with a slot.
    pub(crate) async fn image_render_permit(&self) -> OwnedSemaphorePermit {
        Arc::clone(&self.image_renders)
            .acquire_owned()
            .await
            .expect("the image render semaphore is never closed")
    }

    /// The owner Targets for each MPD URI, in the order the files came in.
    ///
    /// The URI is joined with the MPD `music_directory` to get the canonical
    /// path the index keys on. The caller gets every owner and picks the one
    /// its protocol understands.
    pub(crate) async fn owners_for_uris(
        &self,
        files: &[&str],
    ) -> Result<Vec<Vec<OwnerTarget>>> {
        let base = self.media.state()?.mpd_base();
        let logic = self.logic.read().await;

        Ok(files
            .iter()
            .map(|file| {
                let path = uri_path(file, base.as_deref());
                logic.path_owners.get(&path).cloned().unwrap_or_default()
            })
            .collect())
    }

    /// Evaluates one `POST /api/view` query against the current index.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn view_query(
        &self,
        request: &ViewQueryRequest,
    ) -> std::result::Result<ViewResponse, ViewError> {
        self.logic.blocking_read().view(request)
    }

    /// One library view, resolved and sorted.
    ///
    /// Returns the media type the request resolved to, and the matching ids.
    pub(crate) async fn view(
        &self,
        request: &ViewRequest,
    ) -> (Option<String>, Vec<String>) {
        let logic = self.logic.read().await;
        let library = request.library.as_deref().unwrap_or(DEFAULT_LIBRARY);
        let Some(media_type) =
            library_media_type(&logic, request.media_type.as_deref(), library)
        else {
            return (None, Vec::new());
        };

        let ids = logic.request_view(ViewParams {
            media_type: &media_type,
            library,
            library_filter: request.library_filter.as_deref(),
            sort: request.sort.as_deref().unwrap_or(DEFAULT_SORT),
            filter: request.grouper_filter(),
            order: request.reverse.order(),
        });

        (Some(media_type), ids)
    }

    /// One shelf, resolved and ordered.
    ///
    /// Returns the media type the shelf resolved to, and the matching ids. An
    /// unknown shelf, or one that spans several media types, resolves to
    /// `None`.
    pub(crate) async fn shelf(
        &self,
        request: &ShelfRequest,
    ) -> (Option<String>, Vec<String>) {
        let logic = self.logic.read().await;
        let shelf_name = request.shelf.as_deref().unwrap_or("");
        let resolved = request
            .media_type
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                logic
                    .manifest
                    .shelf_media(shelf_name)
                    .map(ToString::to_string)
            });

        let Some(media_type) = resolved else {
            return (None, Vec::new());
        };

        let ids = logic.request_shelf_view(
            &media_type,
            shelf_name,
            request.order.as_deref(),
            request.reverse.order(),
        );

        (Some(media_type), ids)
    }

    /// One sidebar grouping, resolved.
    ///
    /// Returns the media type the request resolved to, and the buckets of the
    /// requested grouper.
    pub(crate) async fn group(
        &self,
        request: &GroupRequest,
    ) -> (Option<String>, Vec<GrouperBucket>) {
        let logic = self.logic.read().await;
        let library = request.library.as_deref().unwrap_or(DEFAULT_LIBRARY);
        let Some(media_type) =
            library_media_type(&logic, request.media_type.as_deref(), library)
        else {
            return (None, Vec::new());
        };

        let result = logic.request_group(
            &media_type,
            library,
            request.library_filter.as_deref(),
            request.key.as_deref().unwrap_or(""),
        );

        (Some(media_type), result)
    }

    /// Everything the first `/ws` frame carries, read once.
    pub(crate) async fn init_snapshot(&self) -> InitSnapshot {
        let (media, manifest, shelves) = {
            let logic = self.logic.read().await;

            let mut media: BTreeMap<String, BTreeMap<String, Box<RawValue>>> =
                BTreeMap::new();
            for record in logic.all_entities() {
                media
                    .entry(record.media_type.clone())
                    .or_default()
                    .insert(record.id.clone(), record.dict_raw.clone());
            }

            // Inserted in manifest order so shelves keep the order the user
            // declared.
            let mut shelves = Map::new();
            for (key, def) in &logic.manifest.shelves {
                let ids = if let Some(media_type) = single_media(&def.media) {
                    logic.request_shelf_view(media_type, key, None, SortOrder::Forward)
                } else {
                    Vec::new()
                };
                shelves.insert(key.clone(), ids.into());
            }

            (media, logic.manifest.clone(), shelves)
        };

        let actions = self.config.read().await.actions.clone();
        let ui_state = self.ui.read().await.clone();

        InitSnapshot {
            media,
            manifest,
            shelves,
            actions,
            ui_state,
        }
    }

    /// The shelf views of one media type, for the `MEDIA_UPDATED` payload.
    pub(crate) async fn shelves(&self, media_type: &str) -> HashMap<String, Vec<String>> {
        shelves_for(&*self.logic.read().await, media_type)
    }

    /// Every indexed entity key.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn indexed_keys_blocking(&self) -> BTreeSet<EntityKey> {
        self.logic.blocking_read().entity_keys()
    }

    /// Resolves every action target against the in-memory index.
    ///
    /// The stored `raw_json` is the only source, so resolution never touches
    /// disk and cannot disagree with what the daemon serves. Locks are
    /// deduplicated by `(media, id)` in order of first reference, and each
    /// target carries the 1-based index of its lock.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn resolve_action_targets(
        &self,
        targets: &[TargetKey],
    ) -> Result<ActionTargets, ActionTargetError> {
        let config = self.config.blocking_read();
        let registered = config.state.media_types();
        let logic = self.logic.blocking_read();

        let mut locks: Vec<LockFile> = Vec::new();
        let mut resolved: Vec<ActionTarget> = Vec::new();
        let mut lock_indices: HashMap<(String, String), usize> = HashMap::new();

        for target in targets {
            let media = target.media_type();
            if !registered.iter().any(|declared| declared == media) {
                return Err(ActionTargetError::UnknownMedia(media.to_string()));
            }

            let Some(record) = logic.entity_record(media, &target.id) else {
                return Err(ActionTargetError::MissingEntity {
                    media: media.to_string(),
                    id: target.id.clone(),
                });
            };

            let lock =
                LockFile::from_json_str(media, &record.raw_json).map_err(|error| {
                    ActionTargetError::CorruptLock {
                        media: media.to_string(),
                        id: target.id.clone(),
                        message: error.to_string(),
                    }
                })?;
            lock.validate_path(&target.path)
                .map_err(|error| ActionTargetError::InvalidPath(error.to_string()))?;

            let key = (media.to_string(), target.id.clone());
            let lock_index = if let Some(index) = lock_indices.get(&key) {
                *index
            } else {
                let index = locks.len() + 1;
                lock_indices.insert(key, index);
                locks.push(lock);
                index
            };

            resolved.push(ActionTarget {
                media: media.to_string(),
                id: target.id.clone(),
                path: target.path.clone(),
                lock_index,
            });
        }

        Ok(ActionTargets {
            locks,
            targets: resolved,
        })
    }

    /// Rebuilds the whole entity index from the lock files on disk.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn rebuild_index(&self) -> Result<Rescan> {
        let state = self.media.state()?;
        // The index must not change between the scan and the clear, or a
        // concurrent update pass would be wiped. Hold the write lock for the
        // whole rebuild.
        let mut logic = self.logic.blocking_write();
        let parsed: Vec<ParsedEntity> = self.media.scan_locks()?.collect();
        let requests = crate::evaluate::requests_from_parsed(&parsed);
        let evaluations = crate::evaluate::evaluate_requests(
            &self.actor,
            &state.config_path,
            state.compiler_jobs(),
            requests,
            &self.logic_cost,
        )?;
        let mut next =
            LogicEngine::new(state.config_path.clone(), logic.manifest.clone());
        next.set_declared_media(state.media_types());
        for (entity, evaluation) in parsed.into_iter().zip(evaluations) {
            let indexed = crate::update::index_entity_with(&mut next, entity, evaluation);
            if let Some(error) = indexed.error {
                return Err(error);
            }
        }
        self.actor.apply_grouper_groups(&mut next)?;
        next.build_cache();
        let count = next.entity_count();
        let manifest = next.manifest.clone();
        *logic = next;

        Ok(Rescan { count, manifest })
    }

    /// Writes one pass's compiled records into the index under the one write
    /// lock, and reports every entity the index refused.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn ingest(&self, outcome: &PassOutcome) -> Result<IngestResult> {
        let parsed = self.media.ingest(outcome)?;
        let actor = self.actor.clone();
        let mut logic = self.logic.blocking_write();

        crate::update::ingest_outcome(&mut logic, &actor, outcome, parsed)
    }

    /// Runs discovery and one compile pass on the actor's VM.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn discover_and_compile(
        &self,
        scope: &UpdateScope,
        force: ForceMode,
        jobs: Option<usize>,
        sink: &dyn UpdateSink,
    ) -> Result<PassOutcome> {
        let (state, discovery) = self.actor.discover()?;

        self.media
            .run_discovered(&state, &discovery, scope, force, jobs, sink)
    }

    /// The recursive and non-recursive directories the external dependencies
    /// add to the watch set.
    pub(crate) fn extra_watch_dirs(&self) -> Result<WatchDirs> {
        let (recursive, non_recursive) = self.media.extra_watch_dirs()?;

        Ok(WatchDirs {
            recursive,
            non_recursive,
        })
    }

    /// Runs one update request in the background and broadcasts what changed.
    ///
    /// A pass that cannot start still ends every attached stream with `Failed`
    /// then `Finished`, so the CLI reports the failure instead of reading a
    /// truncated stream.
    pub(crate) fn spawn_update(
        self: &Arc<Self>,
        request: UpdateRequest,
        event_txs: Vec<Sender<String>>,
    ) {
        let state = Arc::clone(self);
        let stream_txs = event_txs.clone();
        tokio::spawn(async move {
            let scope = scope_for_request(&request);
            let force = ForceMode::from(request.force);

            match run_scope_update(&state, scope, force, request.jobs, event_txs).await {
                Ok(outcome) => state.broadcast_update(outcome).await,
                Err(e) => {
                    log::error!("Server update failed: {e}");
                    for tx in stream_txs {
                        for line in start_failure_lines(&e.to_string()) {
                            let _ = tx.send(line).await;
                        }
                    }
                }
            }
        });
    }

    /// Sends the logic update and one `MEDIA_UPDATED` per changed media type.
    /// The engine only returns the data; the broadcast lives here so the lower
    /// layer stays blind to WebSocket payloads.
    pub(crate) async fn broadcast_update(&self, outcome: UpdateOutcome) {
        if outcome.logic_changed {
            let manifest = self.logic.read().await.manifest.clone();
            let actions = self.config.read().await.actions.clone();
            self.broadcast(&logic_update_payload(&manifest, &actions));
        }

        for update in outcome.updates {
            self.broadcast(&json!({
                "type": "MEDIA_UPDATED",
                "media_type": update.media_type,
                "updated": update.updated,
                "removed": update.removed,
                "shelves": update.shelves,
            }));
        }
    }
}

/// The `logic` object shared by `INIT` and `LOGIC_UPDATE`.
///
/// The maps are in natural name order. An absent label has no key, and a
/// Grouper always carries its ordered `groups` list.
pub(crate) fn logic_payload(manifest: &LogicManifest) -> Value {
    let mut filters: Vec<_> = manifest.filters.iter().collect();
    filters.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));
    let filter_map: Map<String, Value> = filters
        .into_iter()
        .map(|(name, def)| (name.clone(), unit_entry(def.label.as_deref(), None)))
        .collect();

    let mut groupers: Vec<_> = manifest.groupers.iter().collect();
    groupers.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));
    let grouper_map: Map<String, Value> = groupers
        .into_iter()
        .map(|(name, def)| {
            (
                name.clone(),
                unit_entry(def.label.as_deref(), Some(def.groups.as_slice())),
            )
        })
        .collect();

    let mut orders: Vec<_> = manifest.orders.iter().collect();
    orders.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));
    let order_map: Map<String, Value> = orders
        .into_iter()
        .map(|(name, def)| (name.clone(), unit_entry(def.label.as_deref(), None)))
        .collect();

    json!({
        "filters": Value::Object(filter_map),
        "groupers": Value::Object(grouper_map),
        "orders": Value::Object(order_map)
    })
}

fn unit_entry(label: Option<&str>, groups: Option<&[String]>) -> Value {
    let mut entry = Map::new();
    if let Some(label) = label {
        entry.insert("label".to_string(), json!(label));
    }
    if let Some(groups) = groups {
        entry.insert("groups".to_string(), json!(groups));
    }
    Value::Object(entry)
}

/// The `presets` object shared by `INIT` and `LOGIC_UPDATE`.
///
/// Presets are nested by role and then name, and each entry is already
/// defaulted and validated by the logic layer. Both key levels use natural
/// name order so the same manifest always serializes to the same bytes.
pub(crate) fn presets_payload(manifest: &LogicManifest) -> Value {
    let mut roles: Vec<_> = manifest.presets.roles().collect();
    roles.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));

    let roles: Map<String, Value> = roles
        .into_iter()
        .map(|(role, presets)| {
            let mut names: Vec<(&str, &PresetDef)> = presets
                .iter()
                .map(|(name, def)| (name.as_str(), def))
                .collect();
            names.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));
            let names: Map<String, Value> = names
                .into_iter()
                .map(|(name, def)| (name.to_string(), json!(def)))
                .collect();
            (role.to_string(), Value::Object(names))
        })
        .collect();

    Value::Object(roles)
}

/// The `LOGIC_UPDATE` frame shared by reload, reset, and a changed group list.
pub(crate) fn logic_update_payload(
    manifest: &LogicManifest,
    actions: &ActionMap,
) -> Value {
    json!({
        "type": "LOGIC_UPDATE",
        "manifest": manifest.legacy_wire(),
        "logic": logic_payload(manifest),
        "presets": presets_payload(manifest),
        "actions": actions
    })
}

/// The media type a request targets: the request's own field, else the single
/// media type the library declares.
///
/// An unknown library or one that declares several media types resolves to
/// `None`: serving one of them would be a guess.
fn library_media_type(
    logic: &LogicEngine,
    media_type: Option<&str>,
    library: &str,
) -> Option<String> {
    if let Some(media_type) = media_type.filter(|value| !value.is_empty()) {
        return Some(media_type.to_string());
    }

    logic
        .manifest
        .library_media(library)
        .map(ToString::to_string)
}

/// The shelf views of one media type, keyed by shelf name.
fn shelves_for(logic: &LogicEngine, media_type: &str) -> HashMap<String, Vec<String>> {
    let mut shelves = HashMap::new();
    for (key, def) in &logic.manifest.shelves {
        if !datamile_logic::applies_to(&def.media, media_type) {
            continue;
        }
        shelves.insert(
            key.clone(),
            logic.request_shelf_view(
                media_type,
                key,
                None,
                datamile_logic::SortOrder::Forward,
            ),
        );
    }

    shelves
}

/// The two lines that keep the update stream contract when a pass cannot even
/// start: a `Failed` event, then `Finished` with one failure.
fn start_failure_lines(error: &str) -> [String; 2] {
    let failed = json!({
        "event": "failed",
        "media_type": "-",
        "dir": null,
        "error": error,
    });
    let finished = json!({
        "event": "finished",
        "discovered": 0,
        "added": 0,
        "updated": 0,
        "unchanged": 0,
        "removed": 0,
        "failed": 1,
    });

    [failed.to_string(), finished.to_string()]
}

/// The path an MPD URI names, joined with `music_directory` when it is relative.
fn uri_path(file: &str, base: Option<&Path>) -> PathBuf {
    let path = Path::new(file);
    if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(base) = base {
        base.join(path)
    } else {
        path.to_path_buf()
    }
}
