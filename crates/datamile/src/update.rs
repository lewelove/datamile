//! The `update` subcommand: run one compile pass here or through the daemon's
//! control socket.

use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Mutex, MutexGuard};

use anyhow::{Result, anyhow, bail};
use clap::Args;
use datamile_domain::{
    ForceMode, PassResult, UpdateEvent, UpdateSink, load_discovered, validate_jobs,
};
use datamile_server::{ControlUpdateRequest, ErrorResponse, InstanceError, InstanceLock};

use crate::control_client::{CLI_VERSION, ControlClient};
use crate::{ConfigOption, OutputMode};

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
    pub(crate) async fn run(self, output: OutputMode) -> Result<ExitCode> {
        tokio::task::spawn_blocking(move || run_update(&self, output)).await?
    }
}

fn run_update(args: &UpdateArgs, output: OutputMode) -> Result<ExitCode> {
    let socket_path = datamile_server::control_socket_path().ok_or_else(|| {
        anyhow!("cannot locate the control socket because the home directory is not set")
    })?;

    match ControlClient::connect_at(&socket_path) {
        Ok(mut client) => run_online(&mut client, args, output),
        Err(error) => run_offline(args, output, &socket_path, &error),
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum UpdateLine {
    Error(ErrorResponse),
    Event(UpdateEvent),
}

fn run_online(
    client: &mut ControlClient,
    args: &UpdateArgs,
    output: OutputMode,
) -> Result<ExitCode> {
    let config_path = args.config.explicit_resolved()?;
    let request = ControlUpdateRequest {
        method: "update".to_string(),
        version: CLI_VERSION.to_string(),
        force: args.force,
        jobs: args.jobs,
        config_path,
    };
    client.send(&request)?;

    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let finished;

    loop {
        let Ok(line) = client.read_line() else {
            bail!("The update stream ended without a Finished event");
        };
        let line = line.trim_end_matches(['\r', '\n']);
        let parsed: UpdateLine = serde_json::from_str(line).map_err(|error| {
            anyhow!("The daemon sent an unreadable update line: {error}")
        })?;

        match parsed {
            UpdateLine::Error(error) => {
                if error.ok {
                    bail!("The daemon sent an invalid error object");
                }
                bail!("{}", error.error);
            }
            UpdateLine::Event(event) => {
                if output.prints()
                    && let Err(error) = write_event_line(&mut out, line)
                {
                    if is_broken_pipe(&error) {
                        return Ok(ExitCode::SUCCESS);
                    }
                    return Err(error.into());
                }
                if let UpdateEvent::Finished {
                    discovered,
                    added,
                    updated,
                    unchanged,
                    removed,
                    failed,
                } = event
                {
                    finished = PassResult {
                        discovered,
                        added,
                        updated,
                        unchanged,
                        removed,
                        failed,
                    };
                    break;
                }
            }
        }
    }

    if finished.ok() {
        return Ok(ExitCode::SUCCESS);
    }

    Ok(ExitCode::FAILURE)
}

fn run_offline(
    args: &UpdateArgs,
    output: OutputMode,
    socket_path: &Path,
    connect_error: &io::Error,
) -> Result<ExitCode> {
    validate_jobs(args.jobs).map_err(anyhow::Error::msg)?;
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
    let sink = PrintSink::new(output);
    let result = loaded.run_update(force, args.jobs, &sink)?;
    drop(lock);

    if let Some(error) = sink.into_error()? {
        if is_broken_pipe(&error) {
            return Ok(ExitCode::SUCCESS);
        }
        return Err(error.into());
    }

    if result.ok() {
        return Ok(ExitCode::SUCCESS);
    }

    Ok(ExitCode::FAILURE)
}

/// Prints one event line for a local pass and keeps a broken pipe visible.
struct PrintSink {
    output: OutputMode,
    error: Mutex<Option<io::Error>>,
}

impl PrintSink {
    fn new(output: OutputMode) -> Self {
        Self {
            output,
            error: Mutex::new(None),
        }
    }

    fn error_slot(&self) -> io::Result<MutexGuard<'_, Option<io::Error>>> {
        self.error
            .lock()
            .map_err(|_| io::Error::other("the update output error lock is poisoned"))
    }

    fn into_error(self) -> io::Result<Option<io::Error>> {
        self.error
            .into_inner()
            .map_err(|_| io::Error::other("the update output error lock is poisoned"))
    }

    fn record_error(&self, error: io::Error) {
        match self.error_slot() {
            Ok(mut guard) => {
                if guard.is_none() {
                    *guard = Some(error);
                }
            }
            Err(lock) => log::error!("{lock}"),
        }
    }
}

impl UpdateSink for PrintSink {
    fn stopped(&self) -> bool {
        match self.error.lock() {
            Ok(guard) => guard.is_some(),
            Err(error) => {
                log::error!("the update output error lock is poisoned: {error}");
                true
            }
        }
    }

    fn event(&self, event: &UpdateEvent) {
        if !self.output.prints() {
            return;
        }
        match self.error_slot() {
            Ok(guard) => {
                if guard.is_some() {
                    return;
                }
            }
            Err(error) => {
                log::error!("{error}");
                return;
            }
        }
        let Ok(line) = serde_json::to_string(event) else {
            log::warn!("Cannot encode update event for stdout");
            return;
        };

        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        if let Err(error) = write_event_line(&mut out, &line) {
            self.record_error(error);
        }
    }
}

fn write_event_line(out: &mut impl Write, line: &str) -> io::Result<()> {
    out.write_all(line.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

fn is_broken_pipe(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::BrokenPipe
}
