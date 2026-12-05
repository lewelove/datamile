//! The debounced `notify` loop.
//!
//! The loop owns no domain logic. It asks the media engine to resolve one batch
//! of paths into a typed [`WatchOutcome`], then performs the server-side step:
//! reload the config or run the scope and broadcast the result. It stops when
//! the shutdown signal fires, so a test server leaves no `inotify` watch behind.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use datamile_media::WatchOutcome;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::state::ServerState;
use crate::{ForceMode, default_port};

fn setup_watcher(tx: UnboundedSender<Vec<PathBuf>>) -> RecommendedWatcher {
    RecommendedWatcher::new(
        move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && (event.kind.is_modify()
                    || event.kind.is_create()
                    || event.kind.is_remove())
            {
                let _ = tx.send(event.paths);
            }
        },
        notify::Config::default(),
    )
    .expect("Failed to create inotify watcher")
}

/// The directories watched right now, each with the mode it was registered
/// with. `notify` keeps one watch per path, so a path that moves between
/// recursive and non-recursive must be registered again to change its mode.
pub(crate) type WatchedDirs = HashMap<PathBuf, RecursiveMode>;

/// Starts the watcher. The first `sync_watches` completes before this returns,
/// so an edit made right after startup is never missed.
pub(crate) async fn start(state: Arc<ServerState>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

    let Some((fs_watcher, watched_dirs)) =
        sync_watches(setup_watcher(tx), WatchedDirs::new(), &state).await
    else {
        log::error!("Failed to register the initial watches; hot reload is off");
        return;
    };

    tokio::spawn(async move {
        run_loop(rx, fs_watcher, watched_dirs, state).await;
    });
}

async fn run_loop(
    mut rx: UnboundedReceiver<Vec<PathBuf>>,
    mut watcher: RecommendedWatcher,
    mut watched_dirs: WatchedDirs,
    state: Arc<ServerState>,
) {
    loop {
        tokio::select! {
            () = state.shutdown.wait() => break,
            maybe = rx.recv() => {
                let Some(mut paths) = maybe else {
                    break;
                };

                // Coalesce the burst one edit usually produces. The pass then
                // sees one sorted, deduplicated batch.
                tokio::time::sleep(Duration::from_millis(100)).await;
                while let Ok(more_paths) = rx.try_recv() {
                    paths.extend(more_paths);
                }

                paths.sort();
                paths.dedup();

                handle_paths(&state, &paths).await;

                let Some((next_watcher, next_dirs)) =
                    sync_watches(watcher, watched_dirs, &state).await
                else {
                    log::error!("Failed to refresh the watches; hot reload is off");
                    break;
                };
                watcher = next_watcher;
                watched_dirs = next_dirs;
            }
        }
    }
}

async fn handle_paths(state: &Arc<ServerState>, paths: &[PathBuf]) {
    let config = state.config_snapshot().await;
    let config_dir = config.state.config_dir().to_path_buf();
    let dependencies: HashSet<PathBuf> = config.dependencies.iter().cloned().collect();

    // The resolution reads state files and asks the Lua actor, so it runs off
    // the async executor. The index guard is taken inside that blocking task.
    let state_for_resolve = Arc::clone(state);
    let paths = paths.to_vec();
    let resolved = tokio::task::spawn_blocking(move || {
        let indexed = state_for_resolve.indexed_keys_blocking();
        state_for_resolve.actor.resolve_watch(
            &paths,
            &config_dir,
            &dependencies,
            &indexed,
        )
    })
    .await;

    match resolved {
        Ok(Ok(WatchOutcome::Ignore)) => {}
        Ok(Ok(WatchOutcome::ReloadConfig)) => reload_config(state).await,
        Ok(Ok(WatchOutcome::RunUpdate(scope))) => {
            let result = crate::update::run_scope_update(
                state,
                scope,
                ForceMode::Preserve,
                None,
                Vec::new(),
            )
            .await;
            match result {
                Ok(outcome) => state.broadcast_update(outcome),
                Err(e) => log::error!("Watcher update failed: {e}"),
            }
        }
        Ok(Err(e)) => log::error!("Watcher resolution failed: {e}"),
        Err(e) => log::error!("Watcher resolution task failed: {e}"),
    }
}

/// Reloads config and manifest. A failure is remembered for `GET /api/identity`.
async fn reload_config(server: &Arc<ServerState>) {
    log::info!("Filesystem change: reloading config and logic...");

    let (old_host, old_port) = server.bind_address().await;

    // The reload evaluates the config on the actor thread and re-evaluates the
    // logic hooks for every indexed entity. `reload_config` moves that work to
    // a blocking thread and swaps the config only after it succeeds.
    let snapshot = match server.reload_config().await {
        Ok(snapshot) => snapshot,
        Err(error) => {
            log::error!("Failed to reload config: {error:?}");
            return;
        }
    };

    let (new_host, new_port) = (snapshot.server.host.clone(), snapshot.server.port);

    if let Some(message) = bind_change(&old_host, old_port, &new_host, new_port) {
        log::error!("{message}");
        server.shutdown.request();
    }
}

/// The daemon cannot move its bound address in place, so a reload that changes
/// it must stop the server: a CLI reading the new config would find nothing
/// listening. Returns the log message that says why, or `None` when the bind is
/// unchanged.
pub(crate) fn bind_change(
    old_host: &str,
    old_port: u16,
    new_host: &str,
    new_port: u16,
) -> Option<String> {
    let bound = |host: &str, port: u16| {
        let port = default_port(port);
        let host = if host.is_empty() { "127.0.0.1" } else { host };

        host.parse::<IpAddr>().map_or_else(
            |_| format!("{host}:{port}"),
            |ip| SocketAddr::new(ip, port).to_string(),
        )
    };
    let old = bound(old_host, old_port);
    let new = bound(new_host, new_port);

    (old != new).then(|| {
        format!(
            "bound address changed from {old} to {new}; stopping so the next start binds it"
        )
    })
}

/// The watch calls that bring `active` in line with `needed`.
pub(crate) struct WatchPlan {
    /// Directories that are new or changed mode, with the mode to register.
    pub(crate) register: Vec<(PathBuf, RecursiveMode)>,
    /// Directories that are no longer needed at all.
    pub(crate) unregister: Vec<PathBuf>,
}

/// Compares the active watch set with the needed one.
///
/// A path that needs both modes is registered recursively, because a recursive
/// watch already covers the directory itself.
pub(crate) fn plan_watches(active: &WatchedDirs, needed: &WatchedDirs) -> WatchPlan {
    let mut register = Vec::new();
    let mut unregister = Vec::new();

    for (dir, mode) in needed {
        if active.get(dir) != Some(mode) {
            register.push((dir.clone(), *mode));
        }
    }

    for dir in active.keys() {
        if !needed.contains_key(dir) {
            unregister.push(dir.clone());
        }
    }

    WatchPlan {
        register,
        unregister,
    }
}

/// Makes the watch set match `needed`, dropping watches a reload no longer
/// wants so a long-running daemon does not leak one per removed root.
pub(crate) fn apply_watch_set(
    watcher: &mut RecommendedWatcher,
    watched_dirs: &mut WatchedDirs,
    needed: &WatchedDirs,
) {
    let plan = plan_watches(watched_dirs, needed);

    for dir in plan.unregister {
        // A directory that vanished already lost its watch, so the error only
        // says there is nothing left to remove. The entry still goes away, or
        // the next sync would try to remove it forever.
        if let Err(error) = watcher.unwatch(&dir) {
            log::debug!("Could not unwatch {}: {error}", dir.display());
        }
        watched_dirs.remove(&dir);
    }

    for (dir, mode) in plan.register {
        // A re-watch only adds to the existing mask and keeps the child
        // watches it already made, so a directory that drops from recursive to
        // non-recursive must lose its old watch first. Otherwise every
        // subdirectory stays watched for the life of the daemon.
        let changed_mode = watched_dirs.remove(&dir).is_some();
        if changed_mode && let Err(error) = watcher.unwatch(&dir) {
            log::debug!(
                "Could not unwatch {} before changing its mode: {error}",
                dir.display()
            );
        }

        if let Err(error) = watcher.watch(&dir, mode) {
            log::error!("Could not watch {}: {error}", dir.display());
            continue;
        }
        watched_dirs.insert(dir, mode);
    }
}

/// Brings the watch set in line with the loaded config.
///
/// Testing a directory and registering a watch both hit the filesystem, so the
/// whole step runs on a blocking thread. The watcher is handed over and comes
/// back because it must not be borrowed across the await. `None` means the
/// blocking task died, which leaves no watcher to keep.
async fn sync_watches(
    watcher: RecommendedWatcher,
    watched_dirs: WatchedDirs,
    state: &Arc<ServerState>,
) -> Option<(RecommendedWatcher, WatchedDirs)> {
    let config = state.config_snapshot().await;
    let config_dir = config.state.config_dir().to_path_buf();
    let watch_roots = config.watch_roots.clone();
    let dependencies = config.dependencies.clone();
    let state_for_sync = Arc::clone(state);

    let synced = tokio::task::spawn_blocking(move || {
        let extra = match state_for_sync.extra_watch_dirs() {
            Ok(dirs) => dirs,
            Err(e) => {
                log::error!("Failed to read the external watch dirs: {e}");
                crate::state::WatchDirs {
                    recursive: Vec::new(),
                    non_recursive: Vec::new(),
                }
            }
        };

        // A directory that does not exist yet cannot be watched, so it is
        // left out and picked up by the sync that runs after it appears.
        let mut needed = WatchedDirs::new();

        // The config dir and every media root are recursive. A recursive watch
        // covers the directory itself, so it wins over a non-recursive one.
        let recursive_roots = [config_dir].into_iter().chain(watch_roots);
        for dir in recursive_roots.chain(extra.recursive) {
            if dir.exists() {
                needed.insert(dir, RecursiveMode::Recursive);
            }
        }

        let dependency_dirs = crate::dependency_dirs(&dependencies)
            .into_iter()
            .chain(extra.non_recursive);
        for dir in dependency_dirs {
            if dir.exists() {
                needed.entry(dir).or_insert(RecursiveMode::NonRecursive);
            }
        }

        let mut watcher = watcher;
        let mut watched_dirs = watched_dirs;
        apply_watch_set(&mut watcher, &mut watched_dirs, &needed);

        (watcher, watched_dirs)
    })
    .await;

    match synced {
        Ok(pair) => Some(pair),
        Err(e) => {
            log::error!("Watch sync task failed: {e}");
            None
        }
    }
}
