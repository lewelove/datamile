//! The `x` subcommand: ask the daemon for targets, then run each action here.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::Args;
use datamile_domain::{ActionCtx, MediaVm, load_config_only};
use datamile_fs::expand_path;
use datamile_server::XRequest;

use crate::daemon_client::DaemonClient;

#[derive(Args)]
pub(crate) struct XArgs {
    /// Canonical action name; `-` and `_` are the same name.
    #[arg(value_name = "NAME", required = true)]
    name: String,
    #[arg(long = "dir", value_name = "ENTITY_DIR")]
    dirs: Vec<String>,
    #[arg(long = "media", value_name = "MEDIA_TYPE")]
    media: Option<String>,
    /// Everything after `--` reaches the action unchanged as `ctx.options`.
    #[arg(last = true, value_name = "OPTION")]
    options: Vec<String>,
}

impl XArgs {
    /// The daemon resolves targets because it owns the entity index; the run
    /// itself happens here so interactive actions keep the caller's terminal
    /// and working directory.
    ///
    /// A Lua VM is not `Send`, so it cannot cross an `.await` on a Tokio worker.
    /// The whole sequence runs on one blocking thread instead: the VM is built,
    /// `init.lua` runs once, and the HTTP calls are driven with `block_on` on
    /// that same thread. The VM therefore stays on one stack for its whole life.
    pub(crate) async fn run(self, config_path: PathBuf) -> Result<ExitCode> {
        let handle = tokio::runtime::Handle::current();

        tokio::task::spawn_blocking(move || {
            let loaded = load_config_only(&config_path)?;
            let server = &loaded.config.server;
            let client = DaemonClient::at(&server.host, server.port);

            handle.block_on(client.require_daemon(&config_path))?;

            let request = XRequest {
                name: self.name.replace('-', "_"),
                dirs: resolve_action_dirs(&self.dirs),
                media: self.media,
                options: self.options,
                execute: false,
            };
            let runs = handle.block_on(client.fetch_runs(&request))?;

            Ok(run_locally(
                &loaded.vm,
                &request.name,
                &runs,
                &request.options,
            ))
        })
        .await?
    }
}

/// The daemon only accepts expanded absolute paths, so the CLI expands `~` and
/// resolves `.` here. With no `--dir` the working directory is the target for
/// every action; the daemon decides whether that dir holds an entity.
fn resolve_action_dirs(raw_dirs: &[String]) -> Vec<String> {
    if raw_dirs.is_empty() {
        return vec![canonical_dir(".")];
    }

    raw_dirs.iter().map(|dir| canonical_dir(dir)).collect()
}

/// Runs every resolved target in this process and lets the remaining targets
/// proceed when one fails.
///
/// One failed target makes the whole run a failure, but only after every target
/// had its chance to run.
fn run_locally(
    engine: &MediaVm,
    name: &str,
    runs: &[datamile_server::XRun],
    options: &[String],
) -> ExitCode {
    let isatty = std::io::stdin().is_terminal();
    let mut failed = false;

    for run in runs {
        if let Some(error) = &run.error {
            eprintln!("error: {error}");
            failed = true;
            continue;
        }

        let ctx = ActionCtx {
            lock: run.lock.clone(),
            media: run.media.clone(),
            options: options.to_vec(),
            isatty,
        };

        if let Err(error) = engine.execute_action(name, &ctx) {
            eprintln!("error: {error:#}");
            failed = true;
        }
    }

    if failed {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

/// Turns one raw `--dir` into the absolute path the daemon expects. A path that
/// cannot be canonicalized stays expanded and absolute.
fn canonical_dir(raw: &str) -> String {
    let expanded = expand_path(raw);
    let absolute = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&expanded))
            .unwrap_or(expanded)
    };

    absolute
        .canonicalize()
        .unwrap_or(absolute)
        .to_string_lossy()
        .into_owned()
}
