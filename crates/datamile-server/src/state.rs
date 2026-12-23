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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{
    ActionLock, ActionTarget, ActionTargets, ConfigSnapshot, ForceMode, MediaEngine,
    ParsedEntity, PassOutcome, ResolvedActionTarget, UpdateScope, UpdateSink,
};
use datamile_lock::{EntityKey, LockFile};
use datamile_logic::{
    CachedImageLookup, EntityRecord, FacetDef, LogicEngine, LogicManifest, OwnerTarget,
    PresetDef, ViewError, ViewRequest as ViewQueryRequest, ViewResponse,
};
use datamile_mpd::MpdEngine;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast, watch};

use crate::lua_actor::LuaActor;
use crate::update::{
    IngestResult, UpdateOutcome, UpdateQueue, UpdateRequest, run_scope_update,
    scope_for_request,
};
use crate::{AllowList, Startup};

/// Why one action target could not resolve.
#[derive(Debug)]
pub(crate) enum ActionTargetError {
    InvalidTarget(String),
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
    Task(String),
}

/// Which lock source one action resolution needs.
#[derive(Clone, Copy)]
pub(crate) enum ActionMode {
    Delegate,
    Execute,
}

/// The deduplicated chunks and coordinates one executing action needs.
pub(crate) struct ResolvedActionChunks {
    pub(crate) locks: Vec<ActionLock>,
    pub(crate) targets: Vec<ResolvedActionTarget>,
}

/// The resolved locks and coordinates for one action request.
pub(crate) enum ActionResolution {
    Delegated(ActionTargets),
    Executing(ResolvedActionChunks),
}

/// The validated targets in request order plus the distinct Entities.
struct TargetPlan {
    targets: Vec<ResolvedActionTarget>,
    entities: Vec<(String, String)>,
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

/// One Media type's changed and removed Entity ids for an update frame.
#[derive(Clone, Debug)]
pub(crate) struct MediaUpdateNotice {
    pub(crate) media_type: String,
    pub(crate) changed: Vec<String>,
    pub(crate) removed: Vec<String>,
}

/// One committed state publish shared by every socket.
///
/// Every frame a socket sends from this publish carries `revision`. Base
/// update notifications come before the View frames derived from the publish.
#[derive(Clone, Debug, Default)]
pub(crate) struct StatePublish {
    pub(crate) revision: u64,
    pub(crate) config_changed: bool,
    pub(crate) media_updates: Vec<MediaUpdateNotice>,
    pub(crate) sessions_changed: bool,
}

/// One message on the shared socket broadcast channel.
///
/// A publish is handled by each socket writer so it can send the base update
/// frames first and then recompute that socket's open Views against its own
/// last-sent state. Plain text carries frames that need no revision, such as
/// the fixed `MPD_STATUS` frame.
#[derive(Clone, Debug)]
pub(crate) enum SocketEvent {
    Publish(StatePublish),
    Text(String),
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
    /// One config reload at a time, so a second caller waits for the first.
    reload_lock: tokio::sync::Mutex<()>,
    /// One broadcast channel for every `/ws` client.
    pub(crate) events: broadcast::Sender<SocketEvent>,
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
    /// Monotonic revision of the committed server state.
    revision: AtomicU64,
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
            reload_lock: tokio::sync::Mutex::new(()),
            events,
            mpd,
            images: Arc::new(ImageTaskRegistry::default()),
            image_renders: Arc::new(Semaphore::new(render_jobs)),
            shutdown,
            media,
            actor,
            update_queue: UpdateQueue::default(),
            logic_cost,
            revision: AtomicU64::new(0),
        }
    }

    /// The whole config snapshot. A reload swaps it in one step, so a caller
    /// that keeps this value reads a consistent config even while a reload
    /// runs.
    pub(crate) async fn config_snapshot(&self) -> Arc<ConfigSnapshot> {
        Arc::clone(&*self.config.read().await)
    }

    /// The current committed state revision.
    pub(crate) fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// Advances the committed state revision and returns the new value.
    pub(crate) fn advance_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Broadcasts one snapshot update with the next revision.
    pub(crate) fn broadcast_config_update(&self) {
        let revision = self.advance_revision();
        self.publish(StatePublish {
            revision,
            config_changed: true,
            ..StatePublish::default()
        });
    }

    /// Builds the one snapshot object shared by `GET /api/init` and `/ws`.
    pub(crate) async fn snapshot_payload(
        &self,
        frame_type: Option<&str>,
        revision: u64,
    ) -> Value {
        let manifest = self.logic.read().await.manifest.clone();
        let config = self.config.read().await;
        let media = natural_names(config.state.media_types().iter().cloned());
        let actions = natural_names(config.actions.iter().cloned());
        drop(config);
        let ui_state = self.ui.read().await.clone();

        let mut payload = Map::new();
        if let Some(frame_type) = frame_type {
            payload.insert("type".to_string(), json!(frame_type));
        }
        payload.insert("revision".to_string(), json!(revision));
        payload.insert("media".to_string(), json!(media));
        payload.insert("filters".to_string(), json!(sorted_filters(&manifest)));
        payload.insert("orders".to_string(), json!(sorted_orders(&manifest)));
        payload.insert("facets".to_string(), facets_payload(&manifest));
        payload.insert("presets".to_string(), presets_payload(&manifest));
        payload.insert("actions".to_string(), json!(actions));
        payload.insert("ui_state".to_string(), ui_state);
        Value::Object(payload)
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
        let _reload = self.reload_lock.lock().await;
        match self.reload_snapshot().await {
            Ok(snapshot) => {
                self.replace_config(Arc::clone(&snapshot)).await;
                self.broadcast_config_update();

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
            let (token, snapshot) =
                crate::evaluate::prepare_reload_and_record_boot(&actor, &cost)?;

            let mut current = logic.blocking_write();
            let mut next = current.clone();
            let built = (|| -> Result<()> {
                next.set_declared_media(snapshot.state.media_types());
                let gaps = next.read_chunk_gaps(&snapshot.manifest)?;
                let built = if gaps.is_empty() {
                    HashMap::new()
                } else {
                    actor.build_read_chunks_pending(token, gaps)?
                };
                next.sync_read_chunks(&snapshot.manifest, &built)?;
                let inputs = next.evaluation_inputs();
                let requests = crate::evaluate::requests_from_inputs(&inputs);
                let evaluations = crate::evaluate::evaluate_requests_with(
                    |batch| actor.evaluate_logic_batch_pending(token, batch),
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
                actor.apply_facet_values_pending(token, &mut next)?;
                Ok(())
            })();

            if let Err(error) = built {
                actor.abort_reload(token);
                return Err(error);
            }

            actor.commit_reload(token)?;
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
        self.advance_revision();

        Ok(())
    }

    /// Sends one frame to every connected `/ws` client.
    pub(crate) fn broadcast(&self, payload: &Value) {
        // A JSON value always serializes, and no subscribers is not an error.
        let _ = self.events.send(SocketEvent::Text(payload.to_string()));
    }

    /// Sends one committed state publish to every connected `/ws` client.
    pub(crate) fn publish(&self, publish: StatePublish) {
        let _ = self.events.send(SocketEvent::Publish(publish));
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

    /// Every indexed entity key.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn indexed_keys_blocking(&self) -> BTreeSet<EntityKey> {
        self.logic.blocking_read().entity_keys()
    }

    /// Resolves targets for one action call from the in-memory index.
    ///
    /// A delegated call parses each distinct stored lock from `raw_json` and
    /// loads no bytecode or Lua. An executing call hands each distinct Entity's
    /// full-lock chunk to the Lua actor. Both paths keep request order and
    /// duplicates, and deduplicate locks by `(media, id)` in first-reference
    /// order.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn resolve_action(
        &self,
        targets: &[ActionTarget],
        mode: ActionMode,
    ) -> Result<ActionResolution, ActionTargetError> {
        let config = self.config.blocking_read();
        let declared = config.state.media_types();
        let logic = self.logic.blocking_read();
        let plan = plan_targets(declared, &logic, targets)?;
        let mut delegated_locks = Vec::new();
        let mut chunk_locks = Vec::new();

        for (media, id) in &plan.entities {
            let Some(record) = logic.entity_record(media, id) else {
                return Err(ActionTargetError::MissingEntity {
                    media: media.clone(),
                    id: id.clone(),
                });
            };

            match mode {
                ActionMode::Delegate => {
                    let lock = LockFile::from_json_str(media, &record.raw_json).map_err(
                        |error| ActionTargetError::CorruptLock {
                            media: media.clone(),
                            id: id.clone(),
                            message: error.to_string(),
                        },
                    )?;
                    delegated_locks.push(lock);
                }
                ActionMode::Execute => {
                    chunk_locks
                        .push(ActionLock::Bytecode(record.chunks.full_lock.clone()));
                }
            }
        }

        match mode {
            ActionMode::Delegate => Ok(ActionResolution::Delegated(ActionTargets {
                locks: delegated_locks,
                targets: plan.targets,
            })),
            ActionMode::Execute => {
                Ok(ActionResolution::Executing(ResolvedActionChunks {
                    locks: chunk_locks,
                    targets: plan.targets,
                }))
            }
        }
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
        let parsed: Vec<ParsedEntity> = self.actor.scan_locks()?;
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
        self.actor.apply_facet_values(&mut next)?;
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
                Ok(outcome) => state.broadcast_update(outcome),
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

    /// Sends one state publish with the config flag and one `MEDIA_UPDATE`
    /// notice per changed Media type. The engine only returns the data; the
    /// broadcast lives here so the lower layer stays blind to WebSocket frames.
    pub(crate) fn broadcast_update(&self, outcome: UpdateOutcome) {
        if !outcome.logic_changed && outcome.updates.is_empty() {
            return;
        }

        let revision = self.advance_revision();
        let mut media_updates: Vec<MediaUpdateNotice> = outcome
            .updates
            .into_iter()
            .filter_map(|update| {
                let changed = sorted_ids(update.changed);
                let removed = sorted_ids(update.removed);
                if changed.is_empty() && removed.is_empty() {
                    return None;
                }
                Some(MediaUpdateNotice {
                    media_type: update.media_type,
                    changed,
                    removed,
                })
            })
            .collect();
        media_updates.sort_by(|left, right| {
            alphanumeric_sort::compare_str(&left.media_type, &right.media_type)
        });

        self.publish(StatePublish {
            revision,
            config_changed: outcome.logic_changed,
            media_updates,
            sessions_changed: false,
        });
    }
}

/// The Filter names in natural name order.
fn sorted_filters(manifest: &LogicManifest) -> Vec<String> {
    natural_names(manifest.filters.keys().cloned())
}

/// The Order names in natural name order.
fn sorted_orders(manifest: &LogicManifest) -> Vec<String> {
    natural_names(manifest.orders.keys().cloned())
}

/// One name list in natural name order.
fn natural_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_by(|a, b| alphanumeric_sort::compare_str(a, b));
    names
}

/// Entity ids in natural name order with duplicates removed.
fn sorted_ids(ids: Vec<String>) -> Vec<String> {
    let mut sorted = natural_names(ids);
    sorted.dedup();
    sorted
}

/// The Facet map in natural name order, each with its ordered values.
fn facets_payload(manifest: &LogicManifest) -> Value {
    let mut facets: Vec<(&String, &FacetDef)> = manifest.facets.iter().collect();
    facets.sort_by(|a, b| alphanumeric_sort::compare_str(a.0, b.0));
    let facets: Map<String, Value> = facets
        .into_iter()
        .map(|(name, def)| (name.clone(), json!(def.values)))
        .collect();
    Value::Object(facets)
}

/// The `presets` object shared by `INIT` and the HTTP snapshot.
///
/// Presets are nested by role and then name. Both key levels use natural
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

/// Validates every target and builds the deduplicated lock order.
///
/// Request order and duplicates stay in `targets`; `entities` holds one key per
/// distinct `(media, id)` in first-reference order.
fn plan_targets(
    declared: &[String],
    logic: &LogicEngine,
    targets: &[ActionTarget],
) -> Result<TargetPlan, ActionTargetError> {
    // Check every request shape before any index lookup, so a malformed later
    // target still answers 400 when an earlier target is missing.
    for target in targets {
        target
            .validate()
            .map_err(ActionTargetError::InvalidTarget)?;
        if !declared.iter().any(|media| media == &target.media) {
            return Err(ActionTargetError::UnknownMedia(target.media.clone()));
        }
    }

    let mut resolved = Vec::with_capacity(targets.len());
    let mut entities: Vec<(String, String)> = Vec::new();
    let mut lock_indices: HashMap<(String, String), usize> = HashMap::new();

    for target in targets {
        if logic.entity_record(&target.media, &target.id).is_none() {
            return Err(ActionTargetError::MissingEntity {
                media: target.media.clone(),
                id: target.id.clone(),
            });
        }

        let key = (target.media.clone(), target.id.clone());
        let lock_index = if let Some(index) = lock_indices.get(&key) {
            *index
        } else {
            entities.push(key.clone());
            let index = entities.len();
            lock_indices.insert(key, index);
            index
        };

        resolved.push(ResolvedActionTarget {
            media: target.media.clone(),
            id: target.id.clone(),
            steps: target.steps.clone(),
            lock_index,
        });
    }

    Ok(TargetPlan {
        targets: resolved,
        entities,
    })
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
