use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use datamile_domain::{
    MPD_CONNECTION_DOWN_ERROR, MPD_DISABLED_ERROR, MpdActionHost, SessionObject,
    build_session,
};
use datamile_mpd::{MpdCommand, MpdEngine, MpdEvent, MpdPrepared};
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
        let current = self
            .inner
            .current
            .read()
            .expect("MPD service lock poisoned");

        MpdView {
            enabled: current.enabled,
            address: current.address.clone(),
            base: current.base.clone(),
            engine: current.engine.clone(),
            run_id: current.run_id,
        }
    }

    pub(crate) fn update_base(&self, base: Option<PathBuf>) {
        let mut current = self
            .inner
            .current
            .write()
            .expect("MPD service lock poisoned");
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
        let mut current = self
            .inner
            .current
            .write()
            .expect("MPD service lock poisoned");
        std::mem::replace(&mut *current, next).stop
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
    logic: Arc<tokio::sync::RwLock<datamile_logic::LogicEngine>>,
    service: MpdService,
}

impl ServerMpdHost {
    pub(crate) fn new(
        logic: Arc<tokio::sync::RwLock<datamile_logic::LogicEngine>>,
        service: MpdService,
    ) -> Self {
        Self { logic, service }
    }
}

impl ServerMpdHost {
    fn enabled_view(&self) -> std::result::Result<MpdView, String> {
        let view = self.service.view();
        if !view.enabled {
            return Err(MPD_DISABLED_ERROR.to_string());
        }
        Ok(view)
    }
}

impl MpdActionHost for ServerMpdHost {
    fn session(&self) -> std::result::Result<SessionObject, String> {
        let view = self.service.view();
        if !view.enabled {
            return Ok(SessionObject::Disabled);
        }
        let Some(sample) = view.engine.latest_sample() else {
            return Ok(SessionObject::Unavailable);
        };
        let base = view
            .base
            .ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
        let logic = self.logic.blocking_read();

        build_session(&sample, &base, Instant::now(), &logic.path_owners)
            .map_err(|error| format!("{error:#}"))
    }

    fn ready(&self) -> std::result::Result<(), String> {
        let view = self.enabled_view()?;
        if view.engine.latest_sample().is_none() {
            return Err(MPD_CONNECTION_DOWN_ERROR.to_string());
        }
        Ok(())
    }

    fn execute(&self, command: MpdCommand) -> std::result::Result<(), String> {
        let view = self.enabled_view()?;
        view.engine.execute(command)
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
