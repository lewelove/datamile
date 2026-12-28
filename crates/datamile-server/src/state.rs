//! The daemon's shared state and the domain operations that own its locks.
//!
//! The handles that already own their internals (`mpd`, `shutdown`, `images`,
//! `actor`, `events`, `media`, `update_queue`) are visible inside the crate, so
//! a handler calls them direct instead of through a forwarder. Every raw lock
//! (`RwLock`, `Mutex`) stays private: the domain operations below are the only
//! way to read the values behind them, so a caller cannot hold two locks in an
//! order this type does not expect.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result};
use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{
    ActionLock, ActionTarget, ActionTargets, ConfigSnapshot, ForceMode, MediaEngine,
    ParsedEntity, PassOutcome, ResolvedActionTarget, SessionObject, SessionView,
    UpdateScope, UpdateSink, build_session,
};
use datamile_lock::{EntityKey, LockFile};
use datamile_logic::{
    CachedImageLookup, FacetDef, LogicEngine, LogicManifest, PresetDef, ViewError,
    ViewRequest as ViewQueryRequest, ViewResponse,
};
use datamile_mpd::{MpdConfig, MpdSample};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, broadcast, watch};

use crate::lua_actor::LuaActor;
use crate::mpd_bridge::{MpdLaunch, MpdService, ServerMpdHost};
use crate::update::{
    IngestResult, UpdateOutcome, UpdateQueue, UpdateRequest, run_scope_update,
};
use crate::{AllowList, Startup};

const UPDATE_HINT: &str = "run 'datamile update'";

/// Why one action target could not resolve.
#[derive(Debug)]
pub(crate) enum ActionTargetError {
    UnknownAction(String),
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

impl ActionTargetError {
    /// The error text shared by the HTTP route and the control socket.
    pub(crate) fn message(&self) -> String {
        match self {
            Self::UnknownAction(name) => {
                format!("Action '{name}' is not registered.")
            }
            Self::InvalidTarget(message) => message.clone(),
            Self::UnknownMedia(media) => {
                format!("Media type '{media}' is not registered.")
            }
            Self::MissingEntity { media, id } => {
                format!("Entity ('{media}', '{id}') is not indexed; {UPDATE_HINT}")
            }
            Self::CorruptLock { media, id, message } => {
                format!(
                    "The stored lock for ('{media}', '{id}') is unreadable: {message}"
                )
            }
            Self::Task(message) => {
                format!("target resolution failed: {message}")
            }
        }
    }
}

/// The deduplicated chunks and coordinates one executing action needs.
pub(crate) struct ResolvedActionChunks {
    pub(crate) locks: Vec<ActionLock>,
    pub(crate) targets: Vec<ResolvedActionTarget>,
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

    /// A receiver another task can select on, for example an MPD run.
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

/// Tracks in-flight update work so shutdown can wait for it.
pub(crate) struct WorkTracker {
    count: watch::Sender<usize>,
}

/// Keeps one update task counted until it drops.
pub(crate) struct WorkGuard {
    tracker: Arc<WorkTracker>,
}

impl WorkTracker {
    fn new() -> Self {
        let (count, _receiver) = watch::channel(0usize);
        Self { count }
    }

    fn start(self: &Arc<Self>) -> WorkGuard {
        self.count.send_modify(|count| *count += 1);
        WorkGuard {
            tracker: Arc::clone(self),
        }
    }

    async fn wait_idle(&self) {
        let mut receiver = self.count.subscribe();
        loop {
            if *receiver.borrow_and_update() == 0 {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        self.tracker
            .count
            .send_modify(|count| *count = count.saturating_sub(1));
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
/// Whether one index publish also changed the configuration snapshot.
#[derive(Clone, Copy)]
enum ConfigChange {
    Changed,
    Unchanged,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct StatePublish {
    pub(crate) revision: u64,
    pub(crate) config_changed: bool,
    pub(crate) media_updates: Vec<MediaUpdateNotice>,
    pub(crate) session: Option<SessionObject>,
}

enum RunPublish<'a> {
    Sample(&'a MpdSample),
    Unavailable,
}

/// Stores the new session as the last published object and returns it.
fn record_published_session(
    last_published: &mut Option<SessionObject>,
    session: SessionObject,
) -> SessionObject {
    *last_published = Some(session.clone());
    session
}

/// The translation base for one MPD configuration.
pub(crate) fn mpd_translation_base(mpd: &MpdConfig) -> Result<Option<PathBuf>> {
    if mpd.enabled {
        Ok(Some(
            mpd.music_directory_path().map_err(anyhow::Error::msg)?,
        ))
    } else {
        Ok(None)
    }
}

/// Returns the rebuilt session when it differs outside elapsed from the last
/// published object, and stores it. An equal session returns `None`, so the
/// publish carries no session frame.
fn session_if_changed(
    last_published: &mut Option<SessionObject>,
    rebuilt: SessionObject,
) -> Option<SessionObject> {
    let changed = last_published
        .as_ref()
        .is_none_or(|previous| !previous.same_content_except_elapsed(&rebuilt));
    if !changed {
        return None;
    }

    Some(record_published_session(last_published, rebuilt))
}

pub struct ServerState {
    logic: Arc<RwLock<LogicEngine>>,
    /// The one config snapshot. A reload replaces the whole value, so a reader
    /// never sees half of the old config next to half of the new one.
    config: RwLock<Arc<ConfigSnapshot>>,
    /// The `Host`/`Origin` allowlist the guard and the CORS policy read.
    allow: std::sync::RwLock<AllowList>,
    /// Why the last config reload failed, if it did. Control sessions report
    /// it so a CLI does not load a stale configuration.
    last_reload_error: RwLock<Option<String>>,
    /// One config reload at a time, so a second caller waits for the first.
    reload_lock: tokio::sync::Mutex<()>,
    /// Orders Action runs with reload commits.
    commit_gate: Arc<tokio::sync::RwLock<()>>,
    /// The last published session object, and the lock that serializes
    /// revision assignment with session building and publishing.
    published_session: tokio::sync::Mutex<Option<SessionObject>>,
    /// One broadcast channel for every `/ws` client.
    pub(crate) events: broadcast::Sender<StatePublish>,
    /// The MPD service that owns the active run and translation base.
    pub(crate) mpd: MpdService,
    /// The one host every Action and control MPD call uses.
    pub(crate) mpd_host: Arc<ServerMpdHost>,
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
    /// In-flight update passes that shutdown waits for.
    work: Arc<WorkTracker>,
}

impl ServerState {
    /// Builds the state from the startup result and the three runtime handles.
    pub(crate) fn new(
        startup: Startup,
        actor: LuaActor,
        media: Arc<MediaEngine>,
        shutdown: ShutdownSignal,
        logic_cost: Arc<PoolCost>,
    ) -> Result<Self> {
        let Startup { logic, snapshot } = startup;
        let render_jobs = render_slots(&snapshot);
        let mpd = MpdService::new(shutdown.clone());
        let logic = Arc::new(RwLock::new(logic));
        let host = Arc::new(ServerMpdHost::new(Arc::clone(&logic), mpd.clone()));
        actor.set_mpd_host(Arc::clone(&host) as Arc<dyn datamile_domain::MpdHost>)?;
        let config = Arc::new(snapshot);
        let allow = std::sync::RwLock::new(AllowList::from_config(
            &config.server.host,
            &config.server.allowed_origins,
        ));
        let (events, _) = broadcast::channel(1024);

        Ok(Self {
            logic,
            config: RwLock::new(config),
            allow,
            last_reload_error: RwLock::new(None),
            reload_lock: tokio::sync::Mutex::new(()),
            commit_gate: Arc::new(tokio::sync::RwLock::new(())),
            published_session: tokio::sync::Mutex::new(Some(SessionObject::Disabled)),
            events,
            mpd,
            mpd_host: host,
            images: Arc::new(ImageTaskRegistry::default()),
            image_renders: Arc::new(Semaphore::new(render_jobs)),
            shutdown,
            media,
            actor,
            update_queue: UpdateQueue::default(),
            logic_cost,
            revision: AtomicU64::new(0),
            work: Arc::new(WorkTracker::new()),
        })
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
    pub(crate) async fn broadcast_config_update(&self) {
        self.publish_index_change(ConfigChange::Changed, Vec::new())
            .await;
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
        Value::Object(payload)
    }

    /// The `server.host` and `server.port` the daemon binds.
    pub(crate) async fn bind_address(&self) -> (String, u16) {
        let config = self.config.read().await;

        (config.server.host.clone(), config.server.port)
    }

    /// Counts one update task until its guard drops.
    pub(crate) fn track_work(&self) -> WorkGuard {
        self.work.start()
    }

    /// Waits until every tracked update task ends.
    pub(crate) async fn wait_work_idle(&self) {
        self.work.wait_idle().await;
    }

    /// Holds one Action run against a reload commit.
    pub(crate) async fn commit_read(&self) -> tokio::sync::OwnedRwLockReadGuard<()> {
        Arc::clone(&self.commit_gate).read_owned().await
    }

    /// Holds one reload commit against Actions and open control sessions.
    pub(crate) async fn commit_write(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        Arc::clone(&self.commit_gate).write_owned().await
    }

    /// Re-reads `init.lua`, swaps the Lua VM and the config snapshot, then
    /// tells every client the new manifest.
    ///
    /// A failed configuration load keeps the old config and VM and records the
    /// error for control sessions.
    pub(crate) async fn reload_config(self: &Arc<Self>) -> Result<Arc<ConfigSnapshot>> {
        let _reload = self.reload_lock.lock().await;
        let _commit = self.commit_write().await;
        let result = match self.reload_snapshot().await {
            Ok((snapshot, base)) => {
                let launch = self.replace_config(Arc::clone(&snapshot), base).await;
                self.broadcast_config_update().await;
                if let Some(launch) = launch {
                    self.start_mpd_launch(launch);
                }
                Ok(snapshot)
            }
            Err(error) => Err(error),
        };

        if let Err(error) = &result {
            *self.last_reload_error.write().await = Some(format!("{error:?}"));
        }
        result
    }

    async fn reload_snapshot(&self) -> Result<(Arc<ConfigSnapshot>, Option<PathBuf>)> {
        let actor = self.actor.clone();
        let logic = Arc::clone(&self.logic);
        let cost = Arc::clone(&self.logic_cost);

        tokio::task::spawn_blocking(move || {
            let (token, snapshot) =
                crate::evaluate::prepare_reload_and_record_boot(&actor, &cost)?;
            let base = match mpd_translation_base(snapshot.state.mpd()) {
                Ok(base) => base,
                Err(error) => {
                    actor.abort_reload(token);
                    return Err(error);
                }
            };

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

            Ok::<_, anyhow::Error>((Arc::new(snapshot), base))
        })
        .await
        .context("config reload task panicked")?
    }

    /// Applies the MPD reconcile rule.
    pub(crate) fn reconcile_mpd(
        self: &Arc<Self>,
        mpd: &MpdConfig,
        base: Option<PathBuf>,
    ) -> Option<MpdLaunch> {
        let view = self.mpd.view();

        if !mpd.enabled {
            if view.enabled {
                self.mpd.install_disabled();
            } else if view.base.is_some() {
                self.mpd.update_base(None);
            }
            return None;
        }

        let address = mpd.addr();
        if view.enabled && view.address.as_deref() == Some(address.as_str()) {
            self.mpd.update_base(base);
            return None;
        }

        let stop = self.mpd.child_stop();
        let prepared = datamile_mpd::prepare_actor(address.clone(), stop.subscribe());
        let engine = prepared.engine();
        let run_id = self.mpd.install_run(address, base, engine, stop.clone());
        Some(MpdLaunch {
            prepared,
            run_id,
            stop,
        })
    }

    /// Starts a reconciled run after its commit publish.
    pub(crate) fn start_mpd_launch(self: &Arc<Self>, launch: MpdLaunch) {
        let MpdLaunch {
            prepared,
            run_id,
            stop,
        } = launch;
        let samples = prepared.start();
        crate::mpd_bridge::start_session_bridge(samples, run_id, Arc::clone(self), stop);
    }

    /// Retires the active MPD run and requests its stop signal.
    pub(crate) fn retire_mpd(&self) {
        self.mpd.install_disabled();
    }

    /// Swaps the config and rebuilds the allowlist from it.
    async fn replace_config(
        self: &Arc<Self>,
        snapshot: Arc<ConfigSnapshot>,
        base: Option<PathBuf>,
    ) -> Option<MpdLaunch> {
        let launch = self.reconcile_mpd(snapshot.state.mpd(), base);
        *self.allow.write().expect("allowlist lock poisoned") = AllowList::from_config(
            &snapshot.server.host,
            &snapshot.server.allowed_origins,
        );
        *self.config.write().await = snapshot;
        *self.last_reload_error.write().await = None;
        launch
    }

    /// Why the last config reload failed, for control sessions.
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

    /// Builds one session object from one service view and the current index.
    async fn session_from_view(&self, view: &SessionView) -> Result<SessionObject> {
        let logic = self.logic.read().await;

        build_session(view, &logic.path_owners, Instant::now())
    }

    /// Records the current session as the publish baseline without sending a
    /// frame.
    pub(crate) async fn record_current_session(&self) {
        let session = self.session_object().await;
        *self.published_session.lock().await = Some(session);
    }

    /// Builds one session object and falls back to `unavailable` on failure.
    async fn session_or_unavailable(&self, view: &SessionView) -> SessionObject {
        match self.session_from_view(view).await {
            Ok(session) => session,
            Err(error) => {
                log::error!("Failed to build MPD session: {error:#}");
                SessionObject::Unavailable
            }
        }
    }

    /// The current tagged session object.
    ///
    /// A failed build logs the error and uses the `unavailable` object, so
    /// every frame still carries a valid session.
    pub(crate) async fn session_object(&self) -> SessionObject {
        let view = match self.mpd.session_view() {
            Ok(view) => view,
            Err(error) => {
                log::error!("Failed to build MPD session: {error}");
                return SessionObject::Unavailable;
            }
        };

        self.session_or_unavailable(&view).await
    }

    /// Publishes one new raw MPD sample when its run is still active.
    pub(crate) async fn publish_sample_for_run(&self, run_id: u64, sample: &MpdSample) {
        self.publish_run_session(run_id, RunPublish::Sample(sample))
            .await;
    }

    /// Publishes the unavailable session when the active run loses its
    /// connection.
    pub(crate) async fn publish_unavailable_for_run(&self, run_id: u64) {
        self.publish_run_session(run_id, RunPublish::Unavailable)
            .await;
    }

    async fn publish_run_session(&self, run_id: u64, update: RunPublish<'_>) {
        let _commit = self.commit_read().await;
        let mut last_published = self.published_session.lock().await;
        let view = self.mpd.view();
        if !view.enabled || view.run_id != Some(run_id) {
            return;
        }
        let (rebuilt, is_sample) = match update {
            RunPublish::Sample(sample) => {
                if let Some(base) = view.base {
                    let session_view = SessionView::On {
                        base,
                        sample: Some(sample.clone()),
                    };
                    match self.session_from_view(&session_view).await {
                        Ok(session) => (session, true),
                        Err(error) => {
                            log::error!("Failed to build MPD session: {error:#}");
                            (SessionObject::Unavailable, false)
                        }
                    }
                } else {
                    log::error!(
                        "Failed to build MPD session: mpd.music_directory is not configured"
                    );
                    (SessionObject::Unavailable, false)
                }
            }
            RunPublish::Unavailable => {
                let session_view =
                    view.base.map(|base| SessionView::On { base, sample: None });
                let session = if let Some(session_view) = &session_view {
                    self.session_or_unavailable(session_view).await
                } else {
                    log::error!(
                        "Failed to build MPD session: mpd.music_directory is not configured"
                    );
                    SessionObject::Unavailable
                };
                (session, false)
            }
        };
        let session = if is_sample {
            record_published_session(&mut last_published, rebuilt)
        } else {
            let Some(session) = session_if_changed(&mut last_published, rebuilt) else {
                return;
            };
            session
        };
        let revision = self.advance_revision();
        let _ = self.events.send(StatePublish {
            revision,
            session: Some(session),
            ..StatePublish::default()
        });
    }

    async fn publish_index_change(
        &self,
        config_change: ConfigChange,
        media_updates: Vec<MediaUpdateNotice>,
    ) {
        let mut last_published = self.published_session.lock().await;
        let rebuilt = self.session_object().await;
        let session = session_if_changed(&mut last_published, rebuilt);
        let revision = self.advance_revision();

        let _ = self.events.send(StatePublish {
            revision,
            config_changed: matches!(config_change, ConfigChange::Changed),
            media_updates,
            session,
        });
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

    /// Evaluates one typed View query against the current index.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn view_query(
        &self,
        request: &ViewQueryRequest,
    ) -> std::result::Result<ViewResponse, ViewError> {
        self.logic.blocking_read().view(request)
    }

    /// Parses and evaluates one JSON View request in the documented field order.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn view_query_value(
        &self,
        value: &Value,
    ) -> std::result::Result<(ViewQueryRequest, ViewResponse), ViewError> {
        let logic = self.logic.blocking_read();
        let request = logic.parse_view_request(value)?;
        let response = logic.view(&request)?;

        Ok((request, response))
    }

    /// Every indexed entity key.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn indexed_keys_blocking(&self) -> BTreeSet<EntityKey> {
        self.logic.blocking_read().entity_keys()
    }

    /// Resolves targets for one named Action to its deduplicated locks.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn resolve_named_locks(
        &self,
        name: &str,
        targets: &[ActionTarget],
    ) -> Result<ActionTargets, ActionTargetError> {
        let (plan, logic) = self.action_target_plan(name, targets)?;
        let mut locks = Vec::with_capacity(plan.entities.len());

        for (media, id) in &plan.entities {
            let Some(record) = logic.entity_record(media, id) else {
                return Err(ActionTargetError::MissingEntity {
                    media: media.clone(),
                    id: id.clone(),
                });
            };
            let lock =
                LockFile::from_json_str(media, &record.raw_json).map_err(|error| {
                    ActionTargetError::CorruptLock {
                        media: media.clone(),
                        id: id.clone(),
                        message: error.to_string(),
                    }
                })?;
            locks.push(lock);
        }

        Ok(ActionTargets {
            locks,
            targets: plan.targets,
        })
    }

    /// Resolves targets for one named Action to the full-lock chunks that run
    /// in the Lua actor.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn resolve_named_execution(
        &self,
        name: &str,
        targets: &[ActionTarget],
    ) -> Result<ResolvedActionChunks, ActionTargetError> {
        let (plan, logic) = self.action_target_plan(name, targets)?;
        let mut locks = Vec::with_capacity(plan.entities.len());

        for (media, id) in &plan.entities {
            let Some(record) = logic.entity_record(media, id) else {
                return Err(ActionTargetError::MissingEntity {
                    media: media.clone(),
                    id: id.clone(),
                });
            };
            locks.push(ActionLock::Bytecode(record.chunks.full_lock.clone()));
        }

        Ok(ResolvedActionChunks {
            locks,
            targets: plan.targets,
        })
    }

    fn action_target_plan(
        &self,
        name: &str,
        targets: &[ActionTarget],
    ) -> Result<
        (TargetPlan, tokio::sync::RwLockReadGuard<'_, LogicEngine>),
        ActionTargetError,
    > {
        let config = self.config.blocking_read();
        if !config.actions.contains(name) {
            return Err(ActionTargetError::UnknownAction(name.to_string()));
        }
        let declared = config.state.media_types();
        let logic = self.logic.blocking_read();
        let plan = plan_targets(declared, &logic, targets)?;

        Ok((plan, logic))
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
        request: &UpdateRequest,
        event_txs: Vec<Sender<String>>,
    ) {
        let state = Arc::clone(self);
        let force = ForceMode::from(request.force);
        let jobs = request.jobs;
        tokio::spawn(async move {
            let scope = UpdateScope::All;

            if let Err(e) = run_scope_update(&state, scope, force, jobs, event_txs).await
            {
                log::error!("Server update failed: {e}");
            }
        });
    }

    /// Sends one state publish with the config flag and one `MEDIA_UPDATE`
    /// notice per changed Media type. The engine only returns the data; the
    /// broadcast lives here so the lower layer stays blind to WebSocket frames.
    pub(crate) async fn broadcast_update(&self, outcome: &UpdateOutcome) {
        if !outcome.logic_changed && outcome.updates.is_empty() {
            return;
        }

        let mut media_updates: Vec<MediaUpdateNotice> = outcome
            .updates
            .iter()
            .filter_map(|update| {
                let changed = sorted_ids(update.changed.clone());
                let removed = sorted_ids(update.removed.clone());
                if changed.is_empty() && removed.is_empty() {
                    return None;
                }
                Some(MediaUpdateNotice {
                    media_type: update.media_type.clone(),
                    changed,
                    removed,
                })
            })
            .collect();
        media_updates.sort_by(|left, right| {
            alphanumeric_sort::compare_str(&left.media_type, &right.media_type)
        });

        let config_change = if outcome.logic_changed {
            ConfigChange::Changed
        } else {
            ConfigChange::Unchanged
        };
        self.publish_index_change(config_change, media_updates)
            .await;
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
pub(crate) fn start_failure_lines(error: &str) -> [String; 2] {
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
