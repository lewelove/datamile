mod daemon_client;
mod interface;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use datamile_fs::expand_path;
use datamile_media::{
    ActionCtx, ForceMode, LogSink, MediaState, MediaVm, load_config_only,
    load_discovered, preview_root,
};
use datamile_server::{InstanceError, InstanceLock, UpdateRequest, XRequest};
use serde_json::Value;

use crate::daemon_client::DaemonClient;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    /// Config directory containing init.lua, which is also the root for
    /// `require` and relative storage paths. Default: ~/.config/datamile
    #[arg(long, global = true, value_name = "DIR")]
    config: Option<PathBuf>,
    /// Raise the log filter to debug, which makes `Unchanged` visible.
    #[arg(long, short = 'v', global = true)]
    verbose: bool,
    /// Print nothing.
    #[arg(long, global = true)]
    silent: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Server(ServerArgs),
    Interface(InterfaceArgs),
    Compile(CompileArgs),
    Update(UpdateArgs),
    X(XArgs),
}

impl Commands {
    /// Runs one subcommand against `config_path`.
    ///
    /// Only `update` and `x` can report a failed run while still succeeding as
    /// commands, so only they choose an exit code. Every command returns through
    /// `main`, and nothing terminates the process mid-stack.
    async fn execute(self, config_path: PathBuf) -> Result<ExitCode> {
        match self {
            Self::Server(cmd) => {
                cmd.run(config_path).await?;

                Ok(ExitCode::SUCCESS)
            }
            Self::Interface(cmd) => {
                cmd.run(&config_path)?;

                Ok(ExitCode::SUCCESS)
            }
            Self::Compile(cmd) => {
                cmd.run(&config_path)?;

                Ok(ExitCode::SUCCESS)
            }
            Self::Update(cmd) => cmd.run(config_path).await,
            Self::X(cmd) => cmd.run(config_path).await,
        }
    }
}

/// One daemon per user: the instance lock is taken before anything binds.
#[derive(Args)]
struct ServerArgs {}

impl ServerArgs {
    async fn run(self, config_path: PathBuf) -> Result<()> {
        let _lock = InstanceLock::acquire().map_err(|e| anyhow::anyhow!("{e}"))?;

        datamile_server::run(config_path).await
    }
}

#[derive(Args)]
struct InterfaceArgs {
    #[arg(value_name = "NAME")]
    name: Option<String>,
}

impl InterfaceArgs {
    fn run(self, config_path: &Path) -> Result<()> {
        interface::execute(config_path, self.name)
    }
}

fn roots_under<'a>(
    state: &'a MediaState,
    path: &Path,
    media_type: Option<&str>,
) -> Vec<&'a datamile_media::DiscoveredRoot> {
    state
        .roots
        .iter()
        .filter(|root| media_type.is_none_or(|mt| root.media_type == mt))
        .filter(|root| {
            root.dir == path || root.dir.starts_with(path) || path.starts_with(&root.dir)
        })
        .collect()
}

#[derive(Args)]
struct CompileArgs {
    #[arg(value_name = "PATH", required = true)]
    path: String,
    #[arg(long = "type", value_name = "MEDIA_TYPE")]
    media_type: Option<String>,
    #[arg(long)]
    pretty: bool,
}

impl CompileArgs {
    /// Renders locks and prints them. Nothing is written in the roots.
    fn run(self, config_path: &Path) -> Result<()> {
        let loaded = load_discovered(config_path)?;
        let path = expand_path(&self.path)
            .canonicalize()
            .unwrap_or_else(|_| expand_path(&self.path));
        let roots = roots_under(&loaded.state, &path, self.media_type.as_deref());

        if roots.is_empty() {
            bail!("no media root matches {}", path.display());
        }

        for root in roots {
            let lock = preview_root(
                &loaded.vm,
                &root.media_type,
                &root.dir,
                &loaded.state.cache_root,
            )?;
            if self.pretty {
                println!("{lock}");
            } else {
                let value: Value = serde_json::from_str(&lock)?;
                println!("{}", serde_json::to_string(&value)?);
            }
        }

        Ok(())
    }
}

#[derive(Args)]
struct UpdateArgs {
    #[arg(value_name = "PATH")]
    path: Option<String>,
    #[arg(long = "type", value_name = "MEDIA_TYPE")]
    media_type: Option<String>,
    #[arg(long)]
    force: bool,
    #[arg(long, short = 'j')]
    jobs: Option<usize>,
}

impl UpdateArgs {
    async fn run(self, config_path: PathBuf) -> Result<ExitCode> {
        let force = ForceMode::from(self.force);
        let path = self.path.map(|p| {
            let expanded = expand_path(&p);
            expanded.canonicalize().unwrap_or(expanded)
        });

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
            loaded.run_update(
                path,
                self.media_type.as_deref(),
                force,
                self.jobs,
                &LogSink,
            )?
        } else {
            let loaded = load_config_only(&config_path)?;
            let server = &loaded.config.server;
            let client = DaemonClient::at(&server.host, server.port);

            client.require_identity(&config_path).await?;

            let request = UpdateRequest {
                path: path.map(|p| p.to_string_lossy().into_owned()),
                media_type: self.media_type,
                force: matches!(force, ForceMode::Force),
                jobs: self.jobs,
                ..UpdateRequest::preserve()
            };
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

#[derive(Args)]
struct XArgs {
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
    async fn run(self, config_path: PathBuf) -> Result<ExitCode> {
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
            eprintln!("error: {error}");
            failed = true;
        }
    }

    if failed {
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

/// The daemon only accepts expanded absolute paths, so the CLI expands `~` and
/// resolves `.` against the shell's working directory first.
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

fn init_logger(level: log::LevelFilter) {
    simple_logger::SimpleLogger::new()
        .with_level(level)
        .with_module_level("mpd_protocol", log::LevelFilter::Warn)
        .with_module_level("mpd_client", log::LevelFilter::Warn)
        .with_module_level("tracing", log::LevelFilter::Warn)
        .env()
        .init()
        .ok();
}

#[tokio::main]
async fn main() -> ExitCode {
    // The filter is chosen after parsing, because `-v` and `--silent` are flags.
    let cli = Cli::parse();
    let level = if cli.silent {
        log::LevelFilter::Off
    } else if cli.verbose {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };
    init_logger(level);

    // The config path is resolved once and passed down as a value. No global
    // static holds it, so every command loads exactly the path it was given.
    let config_path = match datamile_media::resolve_config_path(cli.config.as_deref())
        .context("Failed to resolve init.lua")
    {
        Ok(path) => path,
        Err(err) => return report_error(&err),
    };

    match cli.command.execute(config_path).await {
        Ok(code) => code,
        Err(err) => report_error(&err),
    }
}

/// Prints one top-level failure with its full context chain and returns the
/// failure exit code.
fn report_error(err: &anyhow::Error) -> ExitCode {
    eprintln!("Error: {err:#}");

    ExitCode::FAILURE
}
