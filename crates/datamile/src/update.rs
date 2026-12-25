//! The `update` subcommand: run one compile pass here or through the daemon.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::Args;
use datamile_domain::{
    ForceMode, LogSink, load_config_only, load_discovered, validate_jobs,
};
use datamile_server::{InstanceError, InstanceLock, UpdateRequest};

use crate::daemon_client::DaemonClient;

#[derive(Args)]
pub(crate) struct UpdateArgs {
    #[arg(long)]
    force: bool,
    #[arg(long, short = 'j')]
    jobs: Option<usize>,
}

impl UpdateArgs {
    pub(crate) async fn run(self, config_path: PathBuf) -> Result<ExitCode> {
        // The daemon and the local pass both check this again, but a request
        // that can never run should fail before it is sent or started.
        validate_jobs(self.jobs).map_err(anyhow::Error::msg)?;

        let force = ForceMode::from(self.force);

        // A free lock means no daemon: take it for this pass so a daemon cannot
        // start mid-pass. A busy one means we ask the configured port, and then
        // the config alone is enough: discovery would walk a library the daemon
        // already knows.
        let lock = match InstanceLock::acquire() {
            Ok(lock) => Some(lock),
            Err(InstanceError::Busy { .. }) => None,
            Err(e) => return Err(e.into()),
        };

        let result = if lock.is_some() {
            let loaded = load_discovered(&config_path)?;
            loaded.run_update(force, self.jobs, &LogSink)?
        } else {
            let loaded = load_config_only(&config_path)?;
            let server = &loaded.config.server;
            let client = DaemonClient::at(&server.host, server.port);

            client.require_identity(&config_path).await?;

            let request = UpdateRequest::new(force, self.jobs);
            client.delegate(request, &LogSink).await?
        };

        drop(lock);

        // Any failure in a pass exits non-zero, including under `--silent`.
        if result.ok() {
            return Ok(ExitCode::SUCCESS);
        }

        Ok(ExitCode::FAILURE)
    }
}
