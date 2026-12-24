use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use datamile_domain::{MpdActionHost, SessionObject, build_session};
use datamile_mpd::{MpdCommand, MpdEngine, MpdSample};
use tokio::sync::broadcast;

use crate::state::ServerState;

/// The action host that exposes the daemon's one MPD actor to Lua.
pub(crate) struct ServerMpdHost {
    logic: Arc<tokio::sync::RwLock<datamile_logic::LogicEngine>>,
    mpd: MpdEngine,
    music_directory: Arc<std::sync::RwLock<Option<PathBuf>>>,
}

impl ServerMpdHost {
    pub(crate) fn new(
        logic: Arc<tokio::sync::RwLock<datamile_logic::LogicEngine>>,
        mpd: MpdEngine,
        music_directory: Arc<std::sync::RwLock<Option<PathBuf>>>,
    ) -> Self {
        Self {
            logic,
            mpd,
            music_directory,
        }
    }
}

impl MpdActionHost for ServerMpdHost {
    fn session(&self) -> std::result::Result<SessionObject, String> {
        let Some(sample) = self.mpd.latest_sample() else {
            return Ok(SessionObject::empty());
        };
        let base = self
            .music_directory
            .read()
            .map_err(|_| "MPD directory lock is poisoned".to_string())?
            .clone()
            .ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
        let logic = self.logic.blocking_read();

        match build_session(&sample, &base, Instant::now(), &logic.path_owners) {
            Ok(session) => Ok(session),
            Err(error) => {
                log::error!("Failed to build MPD session: {error:#}");
                Ok(SessionObject::empty())
            }
        }
    }

    fn execute(&self, command: MpdCommand) -> std::result::Result<(), String> {
        self.mpd.execute(command)
    }
}

/// Publishes one new raw MPD sample as one `SESSIONS` frame.
pub(crate) fn start_session_bridge(
    samples: &broadcast::Sender<MpdSample>,
    state: Arc<ServerState>,
) {
    let mut rx = samples.subscribe();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = state.shutdown.wait() => break,
                sample = rx.recv() => {
                    match sample {
                        Ok(sample) => state.publish_sample(&sample).await,
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            log::warn!("MPD session bridge lagged by {skipped} samples");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });
}
