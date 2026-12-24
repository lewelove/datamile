//! The `x` subcommand: send targets to the daemon, then run the action here.
//!
//! The daemon owns the entity index, so it is the one authority for whether a
//! target exists. The CLI reads a lock file only to learn its Media type and
//! Entity id, and it runs the action in its own process so interactive actions
//! keep the caller's terminal and working directory.

use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{ArgMatches, Args};
use datamile_domain::{
    ActionInput, ActionLock, ActionTarget, MpdActionHost, SessionObject, build_session,
    load_config_only,
};
use datamile_fs::expand_path;
use datamile_lock::{LockFile, expand_locator, is_lock_file};
use datamile_mpd::{MpdCommand, MpdEngine, MpdSample};

/// How long an Action waits for the CLI actor to take its first sample.
const MPD_START_TIMEOUT: Duration = Duration::from_secs(2);
use datamile_server::XRequest;

use crate::daemon_client::DaemonClient;

/// The CLI's local MPD actor host for `d.mpd` calls in one Action run.
struct CliMpdHost {
    engine: MpdEngine,
    base: PathBuf,
}

impl MpdActionHost for CliMpdHost {
    fn session(&self) -> std::result::Result<SessionObject, String> {
        let sample = wait_for_sample(&self.engine)
            .ok_or_else(|| "MPD connection is down".to_string())?;
        // The CLI process has no Entity index, so item owner lists stay empty.
        let owners = HashMap::new();
        build_session(&sample, &self.base, Instant::now(), &owners)
            .map_err(|error| format!("{error:#}"))
    }

    fn execute(&self, command: MpdCommand) -> std::result::Result<(), String> {
        if wait_for_sample(&self.engine).is_none() {
            return Err(format!(
                "MPD connection is down for {}",
                command.operation()
            ));
        }
        self.engine.execute(command)
    }
}

/// Waits for the local actor to receive its first sample before an MPD call.
fn wait_for_sample(engine: &MpdEngine) -> Option<MpdSample> {
    let deadline = Instant::now() + MPD_START_TIMEOUT;
    loop {
        if let Some(sample) = engine.latest_sample() {
            return Some(sample);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[derive(Args)]
pub(crate) struct XArgs {
    /// Action name. A `-` and a `_` name the same action.
    #[arg(value_name = "NAME", required = true, index = 1)]
    name: String,
    /// One exact target: a lock-rooted locator and the entity id.
    #[arg(
        id = "target",
        short = 't',
        long = "target",
        value_names = ["LOCATOR", "ID"],
        num_args = 2,
        action = clap::ArgAction::Append
    )]
    _targets: Vec<String>,
    /// One lock file, and an optional locator inside the lock.
    #[arg(
        id = "lock",
        short = 'l',
        long = "lock",
        value_names = ["FILE", "LOCATOR"],
        num_args = 1..=2,
        action = clap::ArgAction::Append
    )]
    _locks: Vec<String>,
    /// Everything after `--` reaches the action unchanged as `ctx.options`.
    #[arg(last = true, value_name = "OPTION", index = 2)]
    options: Vec<String>,
}

/// One target flag, in the order the caller wrote it.
enum TargetFlag {
    Target {
        locator: String,
        id: String,
    },
    Lock {
        file: PathBuf,
        locator: Option<String>,
    },
}

impl TargetFlag {
    fn into_target(self) -> Result<ActionTarget> {
        match self {
            Self::Target { locator, id } => target_from_parts(id, &locator),
            Self::Lock { file, locator } => target_from_lock(&file, locator.as_deref()),
        }
    }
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
    pub(crate) async fn run(
        self,
        config_path: PathBuf,
        matches: &ArgMatches,
    ) -> Result<ExitCode> {
        let matches = matches.clone();
        let handle = tokio::runtime::Handle::current();

        tokio::task::spawn_blocking(move || {
            let loaded = load_config_only(&config_path)?;
            let server = &loaded.config.server;
            let client = DaemonClient::at(&server.host, server.port);

            handle.block_on(client.require_daemon(&config_path))?;

            let targets = Self::targets(&matches)?;
            let name = self.name.replace('-', "_");
            let request = XRequest {
                name: name.clone(),
                targets,
                options: Some(self.options.clone()),
                execute: false,
            };
            let resolved = handle.block_on(client.fetch_targets(&request))?;

            let input = ActionInput {
                locks: resolved.locks.into_iter().map(ActionLock::Lock).collect(),
                targets: resolved.targets,
                options: self.options,
                isatty: std::io::stdin().is_terminal(),
            };

            let mpd_host = if loaded.config.mpd.enabled {
                let base = loaded
                    .config
                    .mpd
                    .music_directory_path()
                    .map_err(anyhow::Error::msg)?;
                let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
                let _runtime = handle.enter();
                let (engine, _samples) =
                    datamile_mpd::start_actor(loaded.config.mpd.addr(), shutdown_rx);
                Some((
                    Arc::new(CliMpdHost { engine, base }) as Arc<dyn MpdActionHost>,
                    shutdown_tx,
                ))
            } else {
                None
            };
            let host = mpd_host.as_ref().map(|(host, _)| Arc::clone(host));
            let result = loaded
                .vm
                .execute_action_with_host(&name, &input, host.as_ref());
            if let Some((_, shutdown)) = mpd_host {
                let _ = shutdown.send(true);
            }
            if let Err(error) = result {
                eprintln!("error: {error:#}");
                return Ok(ExitCode::FAILURE);
            }

            Ok(ExitCode::SUCCESS)
        })
        .await?
    }

    /// Every `-t` and `-l` target, in the exact order the caller wrote them.
    ///
    /// Neither flag means the working directory decides: one lock there names
    /// the target, none runs targetless, and several are ambiguous.
    fn targets(matches: &ArgMatches) -> Result<Vec<ActionTarget>> {
        let mut flags = target_flags(matches)?;
        flags.sort_by_key(|(index, _)| *index);

        if flags.is_empty() {
            return default_targets();
        }

        flags
            .into_iter()
            .map(|(_, flag)| flag.into_target())
            .collect()
    }
}

/// Every target flag with the argv index where its values start.
fn target_flags(matches: &ArgMatches) -> Result<Vec<(usize, TargetFlag)>> {
    let mut flags = Vec::new();

    for (index, values) in occurrences(matches, "target") {
        let [locator, id] = values.as_slice() else {
            bail!("-t/--target needs a locator and an id");
        };

        flags.push((
            index,
            TargetFlag::Target {
                locator: locator.clone(),
                id: id.clone(),
            },
        ));
    }

    for (index, values) in occurrences(matches, "lock") {
        let (file, locator) = match values.as_slice() {
            [file] => (file.clone(), None),
            [file, locator] => (file.clone(), Some(locator.clone())),
            _ => bail!("-l/--lock needs a file and at most one locator"),
        };

        flags.push((
            index,
            TargetFlag::Lock {
                file: expand_path(&file),
                locator,
            },
        ));
    }

    Ok(flags)
}

/// The values of every occurrence of one append argument, with the argv index
/// where that occurrence starts.
fn occurrences(matches: &ArgMatches, id: &str) -> Vec<(usize, Vec<String>)> {
    let indices: Vec<usize> = matches.indices_of(id).into_iter().flatten().collect();
    let mut cursor = 0;
    let mut result = Vec::new();

    for values in matches.get_occurrences::<String>(id).into_iter().flatten() {
        let values: Vec<String> = values.cloned().collect();
        let Some(&start) = indices.get(cursor) else {
            break;
        };
        cursor += values.len();
        result.push((start, values));
    }

    result
}

/// The target one lock file names, with an optional locator inside it.
fn target_from_lock(file: &Path, locator: Option<&str>) -> Result<ActionTarget> {
    let raw = std::fs::read_to_string(file)
        .with_context(|| format!("cannot read lock '{}'", file.display()))?;
    let lock: LockFile = serde_json::from_str(&raw)
        .with_context(|| format!("cannot parse lock '{}'", file.display()))?;
    let media = lock.media_type;
    let id = lock.entity.id;

    let Some(locator) = locator else {
        return Ok(ActionTarget {
            media,
            id,
            steps: None,
        });
    };

    let expanded = expand_locator(locator.into())?;
    if expanded.media != media {
        bail!(
            "locator names media type '{}', but the lock is '{}'",
            expanded.media,
            media
        );
    }

    Ok(ActionTarget {
        media,
        id,
        steps: non_empty_steps(expanded.steps),
    })
}

/// The target one id and one lock-rooted locator name.
fn target_from_parts(id: String, locator: &str) -> Result<ActionTarget> {
    let expanded = expand_locator(locator.into())?;

    Ok(ActionTarget {
        media: expanded.media,
        id,
        steps: non_empty_steps(expanded.steps),
    })
}

/// An empty steps list means the whole Entity, so omit it like no locator.
fn non_empty_steps(steps: Vec<datamile_lock::Step>) -> Option<Vec<datamile_lock::Step>> {
    (!steps.is_empty()).then_some(steps)
}

/// The target the working directory decides.
///
/// One lock names the target, no lock runs targetless, and several locks are
/// ambiguous because the caller must say which one to use.
fn default_targets() -> Result<Vec<ActionTarget>> {
    let cwd = std::env::current_dir().context("cannot read the working directory")?;
    let entries = std::fs::read_dir(&cwd)
        .with_context(|| format!("cannot read '{}'", cwd.display()))?;

    let mut locks = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.is_file() && is_lock_file(&path) {
            locks.push(path);
        }
    }
    locks.sort();

    match locks.as_slice() {
        [] => Ok(Vec::new()),
        [lock] => Ok(vec![target_from_lock(lock, None)?]),
        _ => {
            let names: Vec<String> = locks
                .iter()
                .map(|path| {
                    path.file_name().map_or_else(
                        || path.to_string_lossy().into_owned(),
                        |name| name.to_string_lossy().into_owned(),
                    )
                })
                .collect();

            bail!(
                "ambiguous locks in '{}' ({}); pass -t/--target <LOCATOR> <ID> or -l/--lock <FILE>",
                cwd.display(),
                names.join(", ")
            )
        }
    }
}
