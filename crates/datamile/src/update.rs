//! The `update` subcommand: run one pass here or through the daemon's control
//! socket. Both paths log the same Update events to stderr.

use std::path::Path;
use std::process::ExitCode;

use anyhow::{Result, anyhow, bail};
use clap::Args;
use datamile_domain::{
    ForceMode, PassResult, UpdateEvent, load_discovered, log_event, validate_jobs,
};
use datamile_server::{ControlUpdateRequest, ErrorResponse, InstanceError, InstanceLock};

use crate::ConfigOption;
use crate::control_client::{CLI_VERSION, ControlClient};

#[derive(Args)]
pub(crate) struct UpdateArgs {
    #[command(flatten)]
    config: ConfigOption,
    #[arg(long)]
    force: bool,
    #[arg(long, short = 'j', allow_negative_numbers = true)]
    jobs: Option<i64>,
}

impl UpdateArgs {
    pub(crate) async fn run(self) -> Result<ExitCode> {
        tokio::task::spawn_blocking(move || run_update(&self)).await?
    }
}

fn run_update(args: &UpdateArgs) -> Result<ExitCode> {
    validate_jobs(args.jobs).map_err(anyhow::Error::msg)?;

    let socket_path = datamile_server::control_socket_path().ok_or_else(|| {
        anyhow!("cannot locate the control socket because the home directory is not set")
    })?;

    match ControlClient::connect_at(&socket_path) {
        Ok(mut client) => run_online(&mut client, args),
        Err(error) => run_offline(args, &socket_path, &error),
    }
}

fn unreadable_line(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("The daemon sent an unreadable update line: {error}")
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum UpdateLine {
    Error(ErrorResponse),
    Event(UpdateEvent),
}

fn run_online(client: &mut ControlClient, args: &UpdateArgs) -> Result<ExitCode> {
    let config_path = args.config.explicit_resolved()?;
    let request = ControlUpdateRequest {
        method: "update".to_string(),
        version: CLI_VERSION.to_string(),
        force: args.force,
        jobs: args.jobs,
        config_path,
    };
    client.send(&request)?;

    let finished = loop {
        let Some(line) = client.read_line_optional().map_err(unreadable_line)? else {
            bail!("The update stream ended without a Finished event");
        };
        let line = line.trim_end_matches(['\r', '\n']);
        let parsed: UpdateLine = serde_json::from_str(line).map_err(unreadable_line)?;

        match parsed {
            UpdateLine::Error(error) => {
                if error.ok {
                    bail!("The daemon sent an invalid error object");
                }
                bail!("{}", error.error);
            }
            UpdateLine::Event(event) => {
                log_event(&event);
                if let UpdateEvent::Finished {
                    discovered,
                    added,
                    updated,
                    unchanged,
                    removed,
                    failed,
                } = event
                {
                    break PassResult {
                        discovered,
                        added,
                        updated,
                        unchanged,
                        removed,
                        failed,
                    };
                }
            }
        }
    };

    match client.read_line_optional() {
        Ok(None) => {}
        Ok(Some(_)) => bail!("The daemon sent a line after Finished"),
        Err(error) => {
            return Err(unreadable_line(error));
        }
    }

    if finished.ok() {
        return Ok(ExitCode::SUCCESS);
    }

    Ok(ExitCode::FAILURE)
}

fn run_offline(
    args: &UpdateArgs,
    socket_path: &Path,
    connect_error: &std::io::Error,
) -> Result<ExitCode> {
    let lock = match InstanceLock::acquire() {
        Ok(lock) => lock,
        Err(InstanceError::Busy { path, holder }) => {
            bail!(
                "the instance lock '{}' is held by {holder} and the control socket '{}' did not answer: {connect_error}",
                path.display(),
                socket_path.display()
            );
        }
        Err(error) => return Err(error.into()),
    };

    let config_path = args.config.resolve()?;
    let force = ForceMode::from(args.force);
    let loaded = load_discovered(&config_path)?;
    let result = loaded.run_update(force, args.jobs, &log_event)?;
    drop(lock);

    if result.ok() {
        return Ok(ExitCode::SUCCESS);
    }

    Ok(ExitCode::FAILURE)
}
