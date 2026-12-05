//! The daemon's shared state and the domain operations that own its locks.
//!
//! Every field is private. A handler asks for the value it needs: the config
//! snapshot, the entity index, the UI state or the MPD queue. The locking
//! discipline stays in this file, so a caller can never hold two locks in an
//! order this type does not expect.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use datamile_lock::EntityKey;
use datamile_logic::{
    CachedImageLookup, EntityRecord, LogicEngine, LogicManifest, PlayableLookupItem,
    SortOrder, single_media,
};
use datamile_media::{
    ActionCtx, ActionMap, ConfigSnapshot, ForceMode, MediaEngine, PassOutcome,
    UpdateScope, UpdateSink, WatchOutcome,
};
use datamile_mpd::{MpdCommand, MpdEngine};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::Sender;
use tokio::sync::{RwLock, broadcast, watch};

use crate::AllowList;
use crate::lua_actor::LuaActor;
use crate::update::{
    PendingUpdate, PerTypeUpdates, Refused, UpdateOutcome, UpdateRequest, UpdateState,
    run_scope_update, scope_for_request,
};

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

/// The values startup builds before the first request.
///
/// Grouping them keeps [`ServerState::new`] short and named. The server fills
/// the rest itself, so a caller cannot leave half of the state unset.
pub(crate) struct ServerStateParts {
    pub(crate) logic: LogicEngine,
    pub(crate) config: Arc<ConfigSnapshot>,
    pub(crate) ui_state: Value,
    pub(crate) mpd_engine: MpdEngine,
    pub(crate) shutdown: ShutdownSignal,
    pub(crate) media: Arc<MediaEngine>,
    pub(crate) actor: LuaActor,
}

/// One library view request: which media, which library, how filtered and
/// sorted.
pub(crate) struct ViewQuery<'a> {
    pub(crate) media_type: Option<&'a str>,
    pub(crate) library: &'a str,
    pub(crate) library_filter: Option<&'a str>,
    pub(crate) sort: &'a str,
    /// The grouper key and value; both are present or the filter is absent.
    pub(crate) filter: Option<(&'a str, &'a str)>,
    pub(crate) direction: SortOrder,
}

/// The media type and ids a view or shelf request resolved to.
pub(crate) struct ViewData {
    /// `None` when the request named no media type and the unit declares
    /// several: serving one of them would be a guess.
    pub(crate) media_type: Option<String>,
    pub(crate) ids: Vec<String>,
}

/// One shelf request: which shelf, and how the client wants it ordered.
pub(crate) struct ShelfQuery<'a> {
    pub(crate) media_type: Option<&'a str>,
    pub(crate) shelf: &'a str,
    /// The order key the client picked; `None` keeps the shelf's own order.
    pub(crate) order: Option<&'a str>,
    pub(crate) direction: SortOrder,
}

/// One sidebar grouping request.
pub(crate) struct GroupQuery<'a> {
    pub(crate) media_type: Option<&'a str>,
    pub(crate) library: &'a str,
    pub(crate) library_filter: Option<&'a str>,
    pub(crate) key: &'a str,
}

/// The media type and grouped buckets a group request resolved to.
pub(crate) struct GroupData {
    pub(crate) media_type: Option<String>,
    pub(crate) result: Vec<Value>,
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
    /// One broadcast channel for every `/ws` client.
    events: broadcast::Sender<String>,
    /// The `Host`/`Origin` allowlist the guard and the CORS policy read.
    allow: std::sync::RwLock<AllowList>,
    mpd: MpdEngine,
    image_tasks: Arc<ImageTaskRegistry>,
    /// Last file reported by MPD, used to resolve `playing` action targets.
    playing: RwLock<String>,
    /// Why the last config reload failed, if it did. `/api/identity` reports it
    /// so a CLI refuses to delegate to a daemon with a stale config.
    last_reload_error: RwLock<Option<String>>,
    shutdown_signal: ShutdownSignal,
    /// The concrete media engine. The server owns every broadcast and every
    /// state write around it.
    media: Arc<MediaEngine>,
    /// The one thread that owns the Lua VM.
    actor: LuaActor,
    /// One pass at a time; a request that arrives during a pass waits here.
    update_queue: Mutex<UpdateState>,
}

impl ServerState {
    pub(crate) fn new(parts: ServerStateParts) -> Self {
        let allow = std::sync::RwLock::new(AllowList::from_config(
            &parts.config.server.host,
            &parts.config.server.allowed_origins,
        ));
        let (events, _) = broadcast::channel(1024);

        Self {
            logic: Arc::new(RwLock::new(parts.logic)),
            config: RwLock::new(parts.config),
            ui: RwLock::new(parts.ui_state),
            events,
            allow,
            mpd: parts.mpd_engine,
            image_tasks: Arc::new(ImageTaskRegistry::default()),
            playing: RwLock::new(String::new()),
            last_reload_error: RwLock::new(None),
            shutdown_signal: parts.shutdown,
            media: parts.media,
            actor: parts.actor,
            update_queue: Mutex::new(UpdateState::default()),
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
    /// A failed reload keeps the old config and VM, and is remembered for
    /// `GET /api/identity`, so a CLI refuses to delegate to a daemon that
    /// serves a config the disk no longer has.
    pub(crate) async fn reload_config(&self) -> Result<Arc<ConfigSnapshot>> {
        match self.reload_snapshot().await {
            Ok(snapshot) => {
                let manifest = self.logic.read().await.manifest.clone();
                let actions = snapshot.actions.clone();
                self.replace_config(Arc::clone(&snapshot)).await;
                self.broadcast(&json!({
                    "type": "LOGIC_UPDATE",
                    "manifest": manifest,
                    "actions": actions
                }));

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

        tokio::task::spawn_blocking(move || {
            let snapshot = actor.reload()?;
            let mut logic = logic.blocking_write();
            logic.reload_manifest(
                &snapshot.state.config_path,
                snapshot.manifest.clone(),
                &|media_type, entity| actor.evaluate_logic(media_type, entity),
            );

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

    /// A subscription to the `/ws` broadcast stream.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<String> {
        self.events.subscribe()
    }

    /// Sends one event to every connected `/ws` client.
    pub(crate) fn broadcast(&self, payload: &Value) {
        // A JSON value always serializes, and no subscribers is not an error.
        let _ = self.events.send(payload.to_string());
    }

    /// The stop signal the serve loop and the watcher wait on.
    pub(crate) fn shutdown_signal(&self) -> ShutdownSignal {
        self.shutdown_signal.clone()
    }

    /// Asks the serve loop and the watcher to stop.
    pub(crate) fn request_shutdown(&self) {
        self.shutdown_signal.request();
    }

    /// Resolves once the daemon was asked to stop, now or earlier.
    pub(crate) async fn wait_for_shutdown(&self) {
        self.shutdown_signal.wait().await;
    }

    /// Sends one command to the MPD actor.
    pub(crate) async fn send_mpd(&self, command: MpdCommand) {
        self.mpd.send(command).await;
    }

    /// The file MPD reported last, as `GET /api/playback/current` returns it.
    pub(crate) async fn playing_file(&self) -> String {
        self.playing.read().await.clone()
    }

    /// Remembers the file MPD is playing.
    pub(crate) async fn set_playing_file(&self, file: String) {
        *self.playing.write().await = file;
    }

    /// Claims the one image task for `path`, or waits for the owner.
    pub(crate) fn claim_image(&self, path: PathBuf) -> Option<ImageClaim> {
        self.image_tasks.claim(path)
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

    /// Every playable URI one entity owns, in node order.
    pub(crate) async fn playable_uris(&self, media_type: &str, id: &str) -> Vec<String> {
        let logic = self.logic.read().await;

        match logic.entity_record(media_type, id) {
            Some(record) => record.playable_uris.clone(),
            None => Vec::new(),
        }
    }

    /// The image lookup item one address points at.
    pub(crate) async fn image_lookup(&self, address: &str) -> Option<CachedImageLookup> {
        self.logic.read().await.image_lookup.get(address).cloned()
    }

    /// The image addresses that match the requested names and addresses.
    ///
    /// An empty list means "no filter", not "match nothing". The two filters
    /// are independent: an address must match every filter that is present.
    pub(crate) async fn image_addresses(
        &self,
        names: Option<&[String]>,
        addresses: Option<&[String]>,
    ) -> Vec<String> {
        let logic = self.logic.read().await;
        let mut matched = HashSet::new();

        let address_filter: Option<HashSet<&str>> = addresses
            .filter(|list| !list.is_empty())
            .map(|list| list.iter().map(String::as_str).collect());
        let name_filter: Option<HashSet<&str>> = names
            .filter(|list| !list.is_empty())
            .map(|list| list.iter().map(String::as_str).collect());

        for record in logic.all_entities() {
            for (namespace, address) in &record.image_namespaces {
                if let Some(filter) = &name_filter
                    && !filter.contains(namespace.as_str())
                {
                    continue;
                }

                if let Some(filter) = &address_filter
                    && !filter.contains(address.as_str())
                {
                    continue;
                }

                matched.insert(address.clone());
            }
        }

        matched.into_iter().collect()
    }

    /// Every index entry that owns each file, in the order the files came in.
    ///
    /// A file can be playable under several media types, so the caller gets
    /// every owner and picks the one its protocol understands.
    pub(crate) async fn playable_owners(
        &self,
        files: &[&str],
    ) -> Vec<Vec<PlayableLookupItem>> {
        let logic = self.logic.read().await;

        files
            .iter()
            .map(|file| {
                let clean = file.trim_start_matches('/');
                let owners = logic
                    .playable_lookup
                    .get(clean)
                    .or_else(|| logic.playable_lookup.get(*file));

                match owners {
                    Some(owners) => owners.clone(),
                    None => Vec::new(),
                }
            })
            .collect()
    }

    /// One library view, resolved and sorted.
    pub(crate) async fn view(&self, query: ViewQuery<'_>) -> ViewData {
        let logic = self.logic.read().await;
        let Some(media_type) =
            library_media_type(&logic, query.media_type, query.library)
        else {
            return ViewData {
                media_type: None,
                ids: Vec::new(),
            };
        };

        let (filter_key, filter_value) = match query.filter {
            Some((key, value)) => (Some(key), Some(value)),
            None => (None, None),
        };
        let ids = logic.request_view(
            &media_type,
            query.library,
            query.library_filter,
            query.sort,
            filter_key,
            filter_value,
            query.direction,
        );

        ViewData {
            media_type: Some(media_type),
            ids,
        }
    }

    /// One shelf, resolved and ordered.
    pub(crate) async fn shelf(&self, query: ShelfQuery<'_>) -> ViewData {
        let logic = self.logic.read().await;
        let resolved = query
            .media_type
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                logic
                    .manifest
                    .shelf_media(query.shelf)
                    .map(ToString::to_string)
            });

        let Some(media_type) = resolved else {
            return ViewData {
                media_type: None,
                ids: Vec::new(),
            };
        };

        let ids = logic.request_shelf_view(
            &media_type,
            query.shelf,
            query.order,
            query.direction,
        );

        ViewData {
            media_type: Some(media_type),
            ids,
        }
    }

    /// One sidebar grouping, resolved.
    pub(crate) async fn group(&self, query: GroupQuery<'_>) -> GroupData {
        let logic = self.logic.read().await;
        let Some(media_type) =
            library_media_type(&logic, query.media_type, query.library)
        else {
            return GroupData {
                media_type: None,
                result: Vec::new(),
            };
        };

        let result = logic.request_group(
            &media_type,
            query.library,
            query.library_filter,
            query.key,
        );

        GroupData {
            media_type: Some(media_type),
            result,
        }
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

    /// Drops the state entries of roots the index refused, so the next pass
    /// compiles them again instead of trusting them as clean.
    pub(crate) fn drop_state_entries(
        &self,
        media_type: &str,
        dirs: &[&Path],
    ) -> Result<()> {
        self.media.drop_state_entries(media_type, dirs)
    }

    /// Every indexed entity key.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn indexed_keys_blocking(&self) -> BTreeSet<EntityKey> {
        self.logic.blocking_read().entity_keys()
    }

    /// The media types that index an entity at each dir, in the same order.
    /// One index read covers the whole batch, so a pass cannot change the
    /// answer between the dirs of one request. Blocks the calling thread, so
    /// call it from a blocking task.
    pub(crate) fn indexed_types_for(&self, dirs: &[PathBuf]) -> Vec<Vec<String>> {
        let logic = self.logic.blocking_read();
        let media_types: Vec<String> = logic
            .media_types()
            .into_iter()
            .map(|(media_type, _)| media_type)
            .collect();

        dirs.iter()
            .map(|dir| {
                media_types
                    .iter()
                    .filter(|media_type| {
                        logic.entity_id_by_path(media_type, dir).is_some()
                    })
                    .cloned()
                    .collect()
            })
            .collect()
    }

    /// Resolves one batch of filesystem events on the Lua actor.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn resolve_watch(
        &self,
        paths: &[PathBuf],
        config_dir: &Path,
        dependencies: &HashSet<PathBuf>,
        indexed: &BTreeSet<EntityKey>,
    ) -> Result<WatchOutcome> {
        self.actor
            .resolve_watch(paths, config_dir, dependencies, indexed)
    }

    /// Rebuilds the whole entity index from the lock files on disk.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn rebuild_index(&self) -> Result<Rescan> {
        let parsed = self.media.scan_locks()?;
        let mut logic = self.logic.blocking_write();
        logic.clear();

        for entity in parsed {
            crate::update::index_entity(&mut logic, &self.actor, entity);
        }
        logic.build_cache();

        Ok(Rescan {
            count: logic.entity_count(),
            manifest: logic.manifest.clone(),
        })
    }

    /// Runs one action for every target on the actor's VM, in order.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn execute_actions(
        &self,
        name: &str,
        targets: Vec<ActionCtx>,
    ) -> Result<Vec<Result<()>>> {
        self.actor.execute_actions(name, targets)
    }

    /// Writes one pass's compiled records into the index under the one write
    /// lock, and reports every entity the index refused.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub(crate) fn ingest(
        &self,
        outcome: &PassOutcome,
    ) -> Result<(PerTypeUpdates, Vec<Refused>)> {
        let parsed = self.media.ingest(outcome)?;
        let actor = self.actor.clone();
        let mut logic = self.logic.blocking_write();

        Ok(crate::update::ingest_outcome(
            &mut logic, &actor, outcome, parsed,
        ))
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

    /// Marks a pass as running, or merges the request behind the running one.
    ///
    /// `Ok(None)` means the request queued and the caller must not run a pass.
    pub(crate) fn begin_update(
        &self,
        pending: PendingUpdate,
    ) -> Result<Option<PendingUpdate>> {
        Ok(self.update_queue_guard()?.begin(pending))
    }

    /// Takes the request that queued behind the finished pass, or marks the
    /// queue idle.
    pub(crate) fn finish_update(&self) -> Result<Option<PendingUpdate>> {
        Ok(self.update_queue_guard()?.finish())
    }

    /// Marks the queue idle after a failed pass and returns what queued.
    pub(crate) fn fail_update(&self) -> Result<Option<PendingUpdate>> {
        Ok(self.update_queue_guard()?.fail())
    }

    fn update_queue_guard(&self) -> Result<std::sync::MutexGuard<'_, UpdateState>> {
        self.update_queue
            .lock()
            .map_err(|_| anyhow!("update queue lock is poisoned"))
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

    /// Sends one `MEDIA_UPDATED` per media type that changed. The engine only
    /// returns the data; the broadcast lives here so the lower layer stays
    /// blind to WebSocket payloads.
    pub(crate) fn broadcast_update(&self, outcome: UpdateOutcome) {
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
