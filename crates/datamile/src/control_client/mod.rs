//! The CLI side of the local control socket protocol.
//!
//! Every request is one LF-terminated JSON object line. The daemon answers
//! one response line, and an error object is reported as a command error.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use anyhow::{Context, Result, bail};
use datamile_domain::{ActionTarget, ActionTargets, MpdCommand, SessionObject};
use datamile_server::{
    ErrorResponse, MAX_CONTROL_LINE, MpdCommandResponse, MpdSessionRequest,
    MpdSessionResponse, OpenSessionRequest, OpenSessionResponse, ResolveTargetsRequest,
    ResolveTargetsResponse,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The CLI crate version the daemon compares in each session request.
pub(crate) const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// One open connection to the daemon control socket.
pub(crate) struct ControlClient {
    reader: BufReader<UnixStream>,
}

impl ControlClient {
    /// Connects to the daemon control socket for the current user.
    pub(crate) fn connect() -> Result<Self> {
        let path = datamile_server::control_socket_path().context(
            "cannot locate the control socket because the home directory is not set",
        )?;
        Self::connect_at(&path).with_context(|| {
            format!(
                "datamile daemon is not running; start it with 'datamile server' (control socket '{}')",
                path.display()
            )
        })
    }

    /// Connects to one explicit control socket path.
    pub(crate) fn connect_at(path: &Path) -> std::io::Result<Self> {
        let stream = UnixStream::connect(path)?;

        Ok(Self {
            reader: BufReader::new(stream),
        })
    }

    /// Opens a session and returns the committed configuration identity.
    pub(crate) fn open_session(&mut self) -> Result<OpenSessionResponse> {
        self.send(&OpenSessionRequest::new(CLI_VERSION))?;
        let response: OpenSessionResponse = self.read_response()?;

        Ok(response)
    }

    /// Resolves action targets through the open session.
    pub(crate) fn resolve_targets(
        &mut self,
        name: &str,
        targets: &[ActionTarget],
    ) -> Result<ActionTargets> {
        self.send(&ResolveTargetsRequest::new(name, targets.to_vec()))?;
        let response: ResolveTargetsResponse = self.read_response()?;

        Ok(ActionTargets {
            locks: response.locks,
            targets: response.targets,
        })
    }

    /// Reads the active MPD session object through the open session.
    pub(crate) fn mpd_session(&mut self) -> Result<SessionObject> {
        self.send(&MpdSessionRequest::new())?;
        let response: MpdSessionResponse = self.read_response()?;

        Ok(response.mpd)
    }

    /// Runs one MPD command through the open session.
    pub(crate) fn mpd_command(&mut self, call: &MpdCommand) -> Result<()> {
        self.send(call)?;
        self.read_response::<MpdCommandResponse>()?;

        Ok(())
    }

    pub(crate) fn send(&mut self, message: &impl Serialize) -> Result<()> {
        let mut bytes =
            serde_json::to_vec(message).context("cannot encode the control request")?;
        bytes.push(b'\n');
        let stream = self.reader.get_mut();
        stream
            .write_all(&bytes)
            .context("cannot write the control request")?;
        stream.flush().context("cannot flush the control request")?;

        Ok(())
    }

    fn read_response<T: DeserializeOwned>(&mut self) -> Result<T> {
        let text = self.read_line()?;
        let answer: Answer<T> = serde_json::from_str(&text)
            .context("the daemon sent an unreadable answer")?;

        match answer {
            Answer::Success(value) => Ok(value),
            Answer::Error(error) => bail!("{}", error.error),
        }
    }

    pub(crate) fn read_line(&mut self) -> Result<String> {
        self.read_line_optional()?
            .context("the daemon closed the control connection")
    }

    pub(crate) fn read_line_optional(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        let read = self
            .reader
            .by_ref()
            .take((MAX_CONTROL_LINE + 2) as u64)
            .read_line(&mut line)
            .context("cannot read the control answer")?;
        if read == 0 {
            return Ok(None);
        }
        let Some(content) = line.strip_suffix('\n') else {
            bail!("the daemon sent a control line that is not LF-terminated");
        };
        if content.len() > MAX_CONTROL_LINE {
            bail!("the control answer exceeds the 1 MiB line limit");
        }

        Ok(Some(line))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer<T> {
    Success(T),
    Error(ErrorResponse),
}
