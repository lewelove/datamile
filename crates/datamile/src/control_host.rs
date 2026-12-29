//! The CLI MPD host that sends `d.mpd` calls through the control session.

use std::sync::{Arc, Mutex};

use datamile_domain::{MpdCommand, MpdHost, SessionObject};
use datamile_fs::{LockGuard, lock_mutex};

use crate::control_client::ControlClient;

/// One control session shared by the CLI VM's `d.mpd` calls.
pub(crate) struct ControlMpdHost {
    client: Mutex<ControlClient>,
}

impl ControlMpdHost {
    /// Wraps one open control session for a Lua VM.
    pub(crate) fn new(client: ControlClient) -> Arc<Self> {
        Arc::new(Self {
            client: Mutex::new(client),
        })
    }

    fn client(&self) -> LockGuard<std::sync::MutexGuard<'_, ControlClient>> {
        lock_mutex(&self.client, "control session")
    }
}

impl MpdHost for ControlMpdHost {
    fn session(&self) -> Result<SessionObject, String> {
        self.client()
            .mpd_session()
            .map_err(|error| format!("{error:#}"))
    }

    fn call(&self, command: MpdCommand) -> Result<(), String> {
        self.client()
            .mpd_command(&command)
            .map_err(|error| format!("{error:#}"))
    }
}
