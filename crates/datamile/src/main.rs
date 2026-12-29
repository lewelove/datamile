//! The `datamile` command line. This file parses the global options and sends
//! each subcommand to its own module.

mod compile;
mod control_client;
mod control_host;
mod eval;
mod interface;
mod update;
mod x;

#[cfg(test)]
mod cli_tests;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{ArgMatches, Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use datamile_server::InstanceLock;

/// The binary picks the allocator for the whole process. One thread often frees
/// memory that another thread allocated: the Tokio workers, the blocking pool,
/// the Lua thread and the Rayon workers all pass JSON documents, config
/// snapshots and locks between them. glibc malloc keeps a separate arena per
/// thread, so this traffic makes the threads contend on shared locks. jemalloc
/// handles it better, so it serves the whole process.
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
struct Cli {
    /// Raise the log filter to debug, which makes `Unchanged` visible.
    #[arg(long, short = 'v', global = true)]
    verbose: bool,
    /// Print nothing.
    #[arg(long, global = true)]
    silent: bool,
    #[command(subcommand)]
    command: Commands,
}

/// One shared `--config <DIR>` option for commands that select a
/// configuration.
#[derive(Args)]
pub(crate) struct ConfigOption {
    /// Configuration directory containing init.lua. Default: ~/.config/datamile
    #[arg(long, value_name = "DIR")]
    config: Option<PathBuf>,
}

/// The canonical directory of the CLI process.
///
/// The `eval` and `x` scopes use it as their execution working directory, so
/// relative `d.fs` calls and child processes stay local to the caller.
pub(crate) fn process_working_dir() -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("cannot read the working directory")?;

    cwd.canonicalize()
        .context("cannot resolve the working directory")
}

impl ConfigOption {
    pub(crate) fn resolve(&self) -> Result<PathBuf> {
        datamile_domain::resolve_config_path(self.config.as_deref())
    }

    pub(crate) fn explicit_resolved(&self) -> Result<Option<PathBuf>> {
        match &self.config {
            Some(path) => Ok(Some(datamile_domain::resolve_config_path(Some(path))?)),
            None => Ok(None),
        }
    }
}

/// One daemon per user: the instance lock is taken before anything binds.
#[derive(Args)]
struct ServerArgs {
    #[command(flatten)]
    config: ConfigOption,
}

impl ServerArgs {
    async fn run(self) -> Result<()> {
        let config_path = self.config.resolve()?;
        let _lock = InstanceLock::acquire().map_err(|e| anyhow::anyhow!("{e}"))?;

        datamile_server::run(config_path).await
    }
}

#[derive(Subcommand)]
enum Commands {
    Server(ServerArgs),
    Interface(interface::InterfaceArgs),
    Compile(compile::CompileArgs),
    Update(update::UpdateArgs),
    Eval(eval::EvalArgs),
    X(x::XArgs),
}

impl Commands {
    /// Runs one subcommand and chooses its exit code.
    ///
    /// Only `update` and `x` can report a failed run while still succeeding as
    /// commands, so only they choose an exit code. Every command returns through
    /// `main`, and nothing terminates the process mid-stack.
    async fn execute(self, x_matches: Option<ArgMatches>) -> Result<ExitCode> {
        match self {
            Self::Server(cmd) => {
                cmd.run().await?;
                Ok(ExitCode::SUCCESS)
            }
            Self::Interface(cmd) => {
                tokio::task::spawn_blocking(move || cmd.run())
                    .await
                    .context("the interface task panicked")??;

                Ok(ExitCode::SUCCESS)
            }
            Self::Compile(cmd) => {
                tokio::task::spawn_blocking(move || cmd.run())
                    .await
                    .context("the compile task panicked")??;

                Ok(ExitCode::SUCCESS)
            }
            Self::Update(cmd) => cmd.run().await,
            Self::Eval(cmd) => cmd.run().await,
            Self::X(cmd) => {
                let matches =
                    x_matches.context("the x subcommand is missing its arguments")?;

                cmd.run(&matches).await
            }
        }
    }
}

fn init_logger(level: log::LevelFilter) -> Result<()> {
    simple_logger::SimpleLogger::new()
        .with_level(level)
        .with_module_level("mpd_protocol", log::LevelFilter::Warn)
        .with_module_level("mpd_client", log::LevelFilter::Warn)
        .with_module_level("tracing", log::LevelFilter::Warn)
        .init()
        .map_err(|error| anyhow::anyhow!("Failed to initialize the logger: {error}"))
}

#[tokio::main]
async fn main() -> ExitCode {
    // The filter is chosen after parsing, because `-v` and `--silent` are flags.
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).expect("clap validated the arguments");
    let level = if cli.silent {
        log::LevelFilter::Off
    } else if cli.verbose {
        log::LevelFilter::Debug
    } else {
        log::LevelFilter::Info
    };
    if let Err(error) = init_logger(level) {
        return report_error(&error);
    }

    let x_matches = matches.subcommand_matches("x").cloned();

    match cli.command.execute(x_matches).await {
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
