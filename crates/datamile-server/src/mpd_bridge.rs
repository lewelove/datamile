use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use datamile_domain::{
    MpdCommand, MpdHost, ServiceState, SessionObject, SessionView, build_session,
    run_mpd_call,
};
use datamile_fs::{LockGuard, lock_read, lock_write};
use datamile_mpd::{MpdEngine, MpdEvent, MpdPrepared};
use tokio::sync::broadcast;

use crate::state::{ServerState, ShutdownSignal};

/// One active run in the MPD service.
struct MpdCurrent {
    enabled: bool,
    address: Option<String>,
    base: Option<PathBuf>,
    engine: MpdEngine,
    stop: Option<ShutdownSignal>,
    run_id: Option<u64>,
}

/// The service view read by the action host and session builder.
#[derive(Clone)]
pub(crate) struct MpdView {
    pub(crate) enabled: bool,
    pub(crate) address: Option<String>,
    pub(crate) base: Option<PathBuf>,
    pub(crate) engine: MpdEngine,
    pub(crate) run_id: Option<u64>,
}

struct MpdServiceInner {
    current: RwLock<MpdCurrent>,
    shutdown: ShutdownSignal,
    next_run_id: AtomicU64,
}

/// The server's one MPD service. It owns the active run and its base.
#[derive(Clone)]
pub(crate) struct MpdService {
    inner: Arc<MpdServiceInner>,
}

impl MpdService {
    pub(crate) fn new(shutdown: ShutdownSignal) -> Self {
        Self {
            inner: Arc::new(MpdServiceInner {
                current: RwLock::new(MpdCurrent {
                    enabled: false,
                    address: None,
                    base: None,
                    engine: MpdEngine::unavailable(),
                    stop: None,
                    run_id: None,
                }),
                shutdown,
                next_run_id: AtomicU64::new(1),
            }),
        }
    }

    pub(crate) fn view(&self) -> MpdView {
        let current = self.current_read();

        MpdView {
            enabled: current.enabled,
            address: current.address.clone(),
            base: current.base.clone(),
            engine: current.engine.clone(),
            run_id: current.run_id,
        }
    }

    pub(crate) fn session_view(&self) -> std::result::Result<SessionView, String> {
        let view = self.view();
        if !view.enabled {
            return Ok(SessionView::Off);
        }
        let base = view
            .base
            .ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
        let sample = view.engine.latest_sample();

        Ok(SessionView::On { base, sample })
    }

    pub(crate) fn update_base(&self, base: Option<PathBuf>) {
        let mut current = self.current_write();
        current.base = base;
    }

    pub(crate) fn install_disabled(&self) {
        let old = self.replace(MpdCurrent {
            enabled: false,
            address: None,
            base: None,
            engine: MpdEngine::unavailable(),
            stop: None,
            run_id: None,
        });
        if let Some(stop) = old {
            stop.request();
        }
    }

    pub(crate) fn install_run(
        &self,
        address: String,
        base: Option<PathBuf>,
        engine: MpdEngine,
        stop: ShutdownSignal,
    ) -> u64 {
        let run_id = self.inner.next_run_id.fetch_add(1, Ordering::SeqCst);
        let old = self.replace(MpdCurrent {
            enabled: true,
            address: Some(address),
            base,
            engine,
            stop: Some(stop),
            run_id: Some(run_id),
        });
        if let Some(stop) = old {
            stop.request();
        }
        run_id
    }

    fn replace(&self, next: MpdCurrent) -> Option<ShutdownSignal> {
        let mut current = self.current_write();
        std::mem::replace(&mut *current, next).stop
    }

    fn current_read(&self) -> LockGuard<std::sync::RwLockReadGuard<'_, MpdCurrent>> {
        lock_read(&self.inner.current, "MPD service")
    }

    fn current_write(&self) -> LockGuard<std::sync::RwLockWriteGuard<'_, MpdCurrent>> {
        lock_write(&self.inner.current, "MPD service")
    }

    pub(crate) fn child_stop(&self) -> ShutdownSignal {
        let stop = ShutdownSignal::default();
        let stop_on_shutdown = stop.clone();
        let run_stop = stop.clone();
        let shutdown = self.inner.shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = shutdown.wait() => stop_on_shutdown.request(),
                () = run_stop.wait() => {}
            }
        });
        stop
    }
}

/// The action host that exposes the daemon's one MPD service to Lua.
pub(crate) struct ServerMpdHost {
    logic: Arc<std::sync::RwLock<datamile_logic::LogicEngine>>,
    service: MpdService,
}

impl ServerMpdHost {
    pub(crate) fn new(
        logic: Arc<std::sync::RwLock<datamile_logic::LogicEngine>>,
        service: MpdService,
    ) -> Self {
        Self { logic, service }
    }
}

impl MpdHost for ServerMpdHost {
    fn session(&self) -> std::result::Result<SessionObject, String> {
        let view = self.service.session_view()?;
        let logic = lock_read(&self.logic, "LogicEngine");

        build_session(&view, &logic.path_owners, Instant::now())
            .map_err(|error| format!("{error:#}"))
    }

    fn call(&self, command: MpdCommand) -> std::result::Result<(), String> {
        let view = self.service.view();
        let service = if view.enabled {
            ServiceState::On
        } else {
            ServiceState::Off
        };

        run_mpd_call(command, service, &view.engine, view.base.as_deref())
    }
}

/// A run whose actor waits for the commit publish before it starts.
pub(crate) struct MpdLaunch {
    pub(crate) prepared: MpdPrepared,
    pub(crate) run_id: u64,
    pub(crate) stop: ShutdownSignal,
}

/// Publishes one new raw MPD sample when its run is still active.
pub(crate) fn start_session_bridge(
    mut samples: broadcast::Receiver<MpdEvent>,
    run_id: u64,
    state: Arc<ServerState>,
    stop: ShutdownSignal,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop.wait() => break,
                update = samples.recv() => {
                    match update {
                        Ok(MpdEvent::Sample(sample)) => {
                            state.publish_sample_for_run(run_id, &sample).await;
                        }
                        Ok(MpdEvent::Disconnected) => {
                            state.publish_unavailable_for_run(run_id).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            log::warn!("MPD session bridge lagged by {skipped} updates");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
}
