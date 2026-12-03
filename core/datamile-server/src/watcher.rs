//! The debounced `notify` loop.
//!
//! The loop owns no domain logic. It asks the media engine to resolve one batch
//! of paths into a typed [`WatchOutcome`], then performs the server-side step:
//! reload the config or run the scope and broadcast the result. It stops when
//! the shutdown signal fires, so a test server leaves no `inotify` watch behind.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use datamile_media::WatchOutcome;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::state::ServerState;
use crate::{ServerConfig, default_port};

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

/// Starts the watcher. The first `sync_watches` completes before this returns,
/// so an edit made right after startup is never missed.
pub(crate) async fn start(state: Arc<ServerState>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();

    let Some((fs_watcher, watched_dirs)) =
        sync_watches(setup_watcher(tx), HashSet::new(), &state).await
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
    mut watched_dirs: HashSet<PathBuf>,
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
    let (config_dir, dependencies) = {
        let guard = state.config.read().await;
        (
            guard.config_dir.clone(),
            guard
                .resolved_dependencies
                .iter()
                .cloned()
                .collect::<HashSet<_>>(),
        )
    };

    // The resolution opens a Lua VM and reads state files, so it runs off the
    // async executor. The logic guard is taken inside that blocking task.
    let media = Arc::clone(&state.media);
    let logic = Arc::clone(&state.logic);
    let paths = paths.to_vec();
    let resolved = tokio::task::spawn_blocking(move || {
        let logic = logic.blocking_read();
        media.resolve_watch(&paths, &config_dir, &dependencies, &logic)
    })
    .await;

    match resolved {
        Ok(Ok(WatchOutcome::Ignore)) => {}
        Ok(Ok(WatchOutcome::ReloadConfig)) => reload_config(state).await,
        Ok(Ok(WatchOutcome::RunUpdate(scope))) => {
            let result = state
                .media
                .update_scope(
                    Arc::clone(&state.logic),
                    scope,
                    datamile_media::ForceMode::Preserve,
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

    // The reload opens a Lua VM, runs discovery and touches the filesystem, so
    // it runs on a blocking thread. The async side takes the logic write lock
    // only inside that task and never across an await.
    let media = Arc::clone(&server.media);
    let logic = Arc::clone(&server.logic);
    let reloaded = tokio::task::spawn_blocking(move || {
        let mut logic = logic.blocking_write();
        media.reload(&mut logic)
    })
    .await;

    let outcome = match reloaded {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(e)) => {
            log::error!("Failed to reload config: {e:?}");
            *server.reload_error.write().await = Some(format!("{e:?}"));
            return;
        }
        Err(e) => {
            log::error!("Config reload task failed: {e}");
            *server.reload_error.write().await = Some(e.to_string());
            return;
        }
    };

    let manifest = server.logic.read().await.manifest.clone();
    let actions = outcome.actions.clone();

    let (old_host, old_port) = {
        let config = server.config.read().await;
        (config.host.clone(), config.port)
    };
    let new_host = outcome.host.clone();
    let new_port = outcome.port;
    let config = ServerConfig::from(outcome);

    server.reload_allow(&config.host, &config.allowed_origins);
    *server.config.write().await = config;
    *server.reload_error.write().await = None;

    let _ = server.tx.send(
        json!({
            "type": "LOGIC_UPDATE",
            "manifest": manifest,
            "actions": actions
        })
        .to_string(),
    );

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

fn apply_watch_set(
    watcher: &mut RecommendedWatcher,
    watched_dirs: &mut HashSet<PathBuf>,
    dirs: HashSet<PathBuf>,
    mode: RecursiveMode,
) {
    for dir in dirs {
        if dir.exists() && watched_dirs.insert(dir.clone()) {
            let _ = watcher.watch(&dir, mode);
        }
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
    watched_dirs: HashSet<PathBuf>,
    state: &Arc<ServerState>,
) -> Option<(RecommendedWatcher, HashSet<PathBuf>)> {
    let (config_dir, watch_roots, dependencies) = {
        let guard = state.config.read().await;
        (
            guard.config_dir.clone(),
            guard.watch_roots.clone(),
            guard.resolved_dependencies.clone(),
        )
    };
    let media = Arc::clone(&state.media);

    let synced = tokio::task::spawn_blocking(move || {
        let (extra_recursive, extra_non_recursive) = match media.extra_watch_dirs() {
            Ok(dirs) => dirs,
            Err(e) => {
                log::error!("Failed to read the external watch dirs: {e}");
                (Vec::new(), Vec::new())
            }
        };

        let mut needed_recursive: HashSet<PathBuf> = HashSet::from([config_dir]);
        needed_recursive.extend(watch_roots);
        needed_recursive.extend(extra_recursive);

        let mut needed_non_recursive: HashSet<PathBuf> =
            crate::dependency_dirs(&dependencies).into_iter().collect();
        needed_non_recursive.extend(extra_non_recursive);

        let mut watcher = watcher;
        let mut watched_dirs = watched_dirs;
        apply_watch_set(
            &mut watcher,
            &mut watched_dirs,
            needed_recursive,
            RecursiveMode::Recursive,
        );
        apply_watch_set(
            &mut watcher,
            &mut watched_dirs,
            needed_non_recursive,
            RecursiveMode::NonRecursive,
        );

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
