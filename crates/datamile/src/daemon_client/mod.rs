//! The one place the CLI talks to a running daemon.
//!
//! Every request here goes to loopback: the instance lock check, the
//! `/api/identity` comparison, the `/api/update` NDJSON stream and the `/api/x`
//! target resolution. The wire types come from `datamile-server`, so the CLI
//! and the daemon can never drift apart.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use datamile_domain::{PassResult, UpdateEvent, UpdateSink};
use datamile_server::{Identity, InstanceLock, UpdateRequest, XRequest, XResponse, XRun};
use serde::Serialize;

#[cfg(test)]
mod tests;

const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
/// A daemon that holds the lock but does not answer in this window is treated
/// as hung, so `datamile x` fails instead of waiting forever.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

/// A daemon the CLI can call, at the address its config names.
pub(crate) struct DaemonClient {
    base_url: String,
    /// One client for every call, so the calls reuse one connection pool.
    client: reqwest::Client,
}

impl DaemonClient {
    /// The daemon at `host:port`, which is what the config's `server` block
    /// names.
    pub(crate) fn at(host: &str, port: u16) -> Self {
        Self {
            base_url: format!("http://{}", datamile_server::client_authority(host, port)),
            client: local_client(),
        }
    }

    /// Fails unless a daemon holds the instance lock and serves this config and
    /// version.
    ///
    /// There is no offline fallback: without a live daemon the CLI cannot
    /// resolve targets, so it refuses before reading any directory.
    pub(crate) async fn require_daemon(&self, config_path: &Path) -> Result<()> {
        let holder = InstanceLock::holder().map_err(|e| anyhow::anyhow!("{e}"))?;
        if holder.is_none() {
            bail!("datamile daemon is not running; start it with 'datamile server'");
        }

        self.require_identity(config_path).await
    }

    /// Fails unless the daemon at the base URL serves this config and version.
    ///
    /// The caller already knows the lock is held, so this only asks the daemon
    /// what it serves.
    pub(crate) async fn require_identity(&self, config_path: &Path) -> Result<()> {
        let identity = self.identity().await.with_context(|| {
            format!(
                "The instance lock is held but {} did not identify itself. The \
                 holder is another CLI, a starting daemon, or a hung daemon.",
                self.base_url
            )
        })?;

        identity
            .check(config_path, CLI_VERSION)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Streams a pass from the daemon, rendering each event through `sink`.
    ///
    /// An unterminated stream is an error: a dropped `Finished` must never turn
    /// a failure into a success.
    pub(crate) async fn delegate(
        &self,
        request: UpdateRequest,
        sink: &dyn UpdateSink,
    ) -> Result<PassResult> {
        let mut response = self.post("/api/update", &request).await?;

        let mut finished = None;
        let mut buffer = String::new();

        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => buffer.push_str(&String::from_utf8_lossy(&chunk)),
                Ok(None) => break,
                Err(e) => return Err(e).context("Update stream broke"),
            }

            while let Some(position) = buffer.find('\n') {
                let line: String = buffer.drain(..=position).collect();
                if let Some(event) = parse_event(&line, sink) {
                    finished = Some(event);
                }
            }
        }

        if let Some(event) = parse_event(&buffer, sink) {
            finished = Some(event);
        }

        finished.context("The update stream ended without a Finished event")
    }

    /// Asks the daemon to resolve action targets against its entity index.
    ///
    /// The daemon owns the index, so only it can say which media type a
    /// directory holds. The action itself runs in the CLI process.
    pub(crate) async fn fetch_runs(&self, request: &XRequest) -> Result<Vec<XRun>> {
        let response = self.post("/api/x", request).await?;

        let response: XResponse = response
            .json()
            .await
            .context("The daemon sent an unreadable action response")?;

        Ok(response.runs)
    }

    /// Posts `body` to `path` and returns the response, or fails with the
    /// daemon's status and message.
    async fn post(&self, path: &str, body: &impl Serialize) -> Result<reqwest::Response> {
        let response = self
            .client
            .post(format!("{}{path}", self.base_url))
            .json(body)
            .send()
            .await
            .context("Failed to reach the running daemon")?;

        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        let detail = match response.text().await {
            Ok(text) => text,
            Err(error) => format!("the body could not be read: {error}"),
        };

        bail!("The daemon answered {path} with {status}: {detail}")
    }

    /// What the daemon says about itself.
    async fn identity(&self) -> Result<Identity> {
        let response = self
            .client
            .get(format!("{}/api/identity", self.base_url))
            .timeout(PROBE_TIMEOUT)
            .send()
            .await
            .context("No answer")?;

        let status = response.status();
        if !status.is_success() {
            bail!("It answered /api/identity with {status}");
        }

        response
            .json::<Identity>()
            .await
            .context("Unreadable identity")
    }
}

/// Every call here is loopback, so an `HTTP_PROXY` in the environment must not
/// route it.
fn local_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("a client with no proxy cannot fail to build")
}

fn parse_event(line: &str, sink: &dyn UpdateSink) -> Option<PassResult> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    let Ok(event) = serde_json::from_str::<UpdateEvent>(line) else {
        log::warn!("Ignoring an unreadable update line: {line}");
        return None;
    };
    sink.event(&event);

    match event {
        UpdateEvent::Finished {
            discovered,
            added,
            updated,
            unchanged,
            removed,
            failed,
        } => Some(PassResult {
            discovered,
            added,
            updated,
            unchanged,
            removed,
            failed,
        }),
        _ => None,
    }
}
