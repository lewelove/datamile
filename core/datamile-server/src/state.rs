use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use datamile_logic::LogicEngine;
use datamile_lua_domain::{ActionMap, InterfaceDef};
use datamile_media::{MediaEngine, UpdateOutcome, UpdateRequest};
use datamile_mpd::{MpdConfig, MpdEngine};
use serde_json::json;
use tokio::sync::mpsc::Sender;
use tokio::sync::{RwLock, broadcast, watch};

use crate::AllowList;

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

#[derive(Clone)]
pub struct ServerConfig {
    /// Every registered `d.media.root` `init` directory, watched recursively.
    pub watch_roots: Vec<PathBuf>,
    pub mpd: MpdConfig,
    pub cache_root: PathBuf,
    pub state_root: PathBuf,
    pub resolved_dependencies: Vec<PathBuf>,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionMap,
    /// Every media type declared by `d.media`, so `POST /api/x` can reject an
    /// unregistered `media` value before it resolves directories.
    pub media_types: Vec<String>,
    pub config_dir: PathBuf,
    /// Canonical path of the loaded `init.lua`. `/api/identity` reports it and a
    /// CLI compares it, so it is resolved once at load time.
    pub config_path: PathBuf,
    pub compiler_jobs: Option<usize>,
    /// `server.host`; the daemon binds it at startup.
    pub host: String,
    /// `server.allowed_origins`; extra hostnames or CIDR blocks next to the
    /// built-in loopback and LAN allowlist.
    pub allowed_origins: Vec<String>,
    /// `server.port`; the daemon binds it and exits if a reload changes it.
    pub port: u16,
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

pub struct ServerState {
    pub logic: Arc<RwLock<LogicEngine>>,
    pub ui_state: RwLock<serde_json::Value>,
    pub tx: broadcast::Sender<String>,
    pub config: RwLock<ServerConfig>,
    /// The `Host`/`Origin` allowlist the guard and the CORS policy read. A
    /// reload replaces it in place, so a new origin works without a restart.
    pub allow: std::sync::RwLock<AllowList>,
    pub mpd_engine: MpdEngine,
    pub image_tasks: Arc<ImageTaskRegistry>,
    /// Last file reported by MPD, used to resolve `playing` action targets.
    pub now_playing: RwLock<String>,
    /// Why the last config reload failed, if it did. `/api/identity` reports it
    /// so a CLI refuses to delegate to a daemon with a stale config.
    pub reload_error: RwLock<Option<String>>,
    /// Stops the server loop when a reload cannot keep serving the current
    /// bound address.
    pub shutdown: ShutdownSignal,
    /// The concrete media engine. The server owns every broadcast and every
    /// state write around it.
    pub media: Arc<MediaEngine>,
}

impl ServerState {
    /// Rebuilds the allowlist from `server.host` and `server.allowed_origins`.
    /// A config reload calls this after it swaps the config.
    pub fn reload_allow(&self, host: &str, allowed_origins: &[String]) {
        // A panic while the list was held leaves it sound, and a reload cannot
        // report an error it has no way to recover from.
        *self.allow.write().expect("allowlist lock poisoned") =
            AllowList::from_config(host, allowed_origins);
    }

    /// Runs one update request in the background and broadcasts what changed.
    ///
    /// A pass that cannot start still ends every attached stream with `Failed`
    /// then `Finished`, so the CLI reports the failure instead of reading a
    /// truncated stream.
    pub fn spawn_update(
        self: &Arc<Self>,
        request: UpdateRequest,
        event_txs: Vec<Sender<String>>,
    ) {
        let state = Arc::clone(self);
        let stream_txs = event_txs.clone();
        tokio::spawn(async move {
            match state
                .media
                .update(Arc::clone(&state.logic), request, event_txs)
                .await
            {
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
    pub fn broadcast_update(&self, outcome: UpdateOutcome) {
        for update in outcome.updates {
            let _ = self.tx.send(
                json!({
                    "type": "MEDIA_UPDATED",
                    "media_type": update.media_type,
                    "updated": update.updated,
                    "removed": update.removed,
                    "shelves": update.shelves,
                })
                .to_string(),
            );
        }
    }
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
