//! The one thread that owns the Lua VM.
//!
//! `mlua::Lua` is neither `Send` nor `Sync`, so it cannot move between tasks.
//! One dedicated blocking thread owns the VM and serves typed commands over a
//! channel. A config reload swaps the VM, so `init.lua` runs once per reload
//! instead of once per request or filesystem event.
//!
//! Every caller already runs on a blocking thread, so the calls are
//! synchronous. The actor thread never calls back into a caller, which is what
//! keeps a command from deadlocking on the caller's own lock.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_domain::{
    ActionCtx, ConfigSnapshot, Discovery, MediaEngine, MediaState, MediaVm, WatchOutcome,
};
use datamile_lock::{EntityKey, EntityLock};
use datamile_logic::EvaluatedEntity;
use tokio::sync::{mpsc, oneshot};

/// How many commands may wait while the actor serves one.
const COMMAND_QUEUE: usize = 16;

/// One request the VM thread serves.
enum Command {
    Reload {
        reply: oneshot::Sender<Result<ConfigSnapshot>>,
    },
    Discover {
        reply: oneshot::Sender<Result<(MediaState, Discovery)>>,
    },
    EvaluateLogic {
        media_type: String,
        entity: Box<EntityLock>,
        reply: oneshot::Sender<Result<EvaluatedEntity>>,
    },
    ResolveWatch {
        paths: Vec<PathBuf>,
        config_dir: PathBuf,
        dependencies: HashSet<PathBuf>,
        indexed: BTreeSet<EntityKey>,
        reply: oneshot::Sender<Result<WatchOutcome>>,
    },
    ExecuteActions {
        name: String,
        targets: Vec<ActionCtx>,
        reply: oneshot::Sender<Vec<Result<()>>>,
    },
}

/// A handle to the VM thread.
///
/// Every method blocks the calling thread until the VM thread answers, so call
/// them from `spawn_blocking` and never straight from an async task.
#[derive(Clone)]
pub struct LuaActor {
    tx: mpsc::Sender<Command>,
}

impl LuaActor {
    /// Starts the one VM thread for `media`.
    pub fn start(media: Arc<MediaEngine>) -> Result<Self> {
        let (tx, rx) = mpsc::channel(COMMAND_QUEUE);

        std::thread::Builder::new()
            .name("datamile-lua".to_string())
            .spawn(move || run_actor(&media, rx))
            .context("the Lua actor thread did not start")?;

        Ok(Self { tx })
    }

    /// Re-reads the config and swaps the VM.
    pub fn reload(&self) -> Result<ConfigSnapshot> {
        self.call(|reply| Command::Reload { reply })?
    }

    /// Runs discovery over the loaded schema.
    ///
    /// The state comes back with the roots, so the caller compiles them
    /// against the same snapshot a reload could not swap in between.
    pub fn discover(&self) -> Result<(MediaState, Discovery)> {
        self.call(|reply| Command::Discover { reply })?
    }

    /// Evaluates the logic hooks for one entity on the VM.
    pub fn evaluate_logic(
        &self,
        media_type: &str,
        entity: &EntityLock,
    ) -> Result<EvaluatedEntity> {
        self.call(|reply| Command::EvaluateLogic {
            media_type: media_type.to_string(),
            entity: Box::new(entity.clone()),
            reply,
        })?
    }

    /// Resolves one batch of filesystem events against the caller's index.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub fn resolve_watch(
        &self,
        paths: &[PathBuf],
        config_dir: &Path,
        dependencies: &HashSet<PathBuf>,
        indexed: &BTreeSet<EntityKey>,
    ) -> Result<WatchOutcome> {
        self.call(|reply| Command::ResolveWatch {
            paths: paths.to_vec(),
            config_dir: config_dir.to_path_buf(),
            dependencies: dependencies.clone(),
            indexed: indexed.clone(),
            reply,
        })?
    }

    /// Runs one action for every target on the one VM, in order.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub fn execute_actions(
        &self,
        name: &str,
        targets: Vec<ActionCtx>,
    ) -> Result<Vec<Result<()>>> {
        self.call(|reply| Command::ExecuteActions {
            name: name.to_string(),
            targets,
            reply,
        })
    }

    /// Sends one command and waits for its reply.
    fn call<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T> {
        let (reply, response) = oneshot::channel();

        self.tx
            .blocking_send(command(reply))
            .map_err(|_| anyhow::anyhow!("the Lua actor is not running"))?;

        response
            .blocking_recv()
            .map_err(|_| anyhow::anyhow!("the Lua actor dropped the reply"))
    }
}

/// The actor loop: one VM, one command at a time.
fn run_actor(media: &MediaEngine, mut rx: mpsc::Receiver<Command>) {
    let mut vm: Option<MediaVm> = None;

    while let Some(command) = rx.blocking_recv() {
        match command {
            Command::Reload { reply } => match media.load() {
                Ok((snapshot, new_vm)) => {
                    vm = Some(new_vm);
                    let _ = reply.send(Ok(snapshot));
                }
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            },
            Command::Discover { reply } => {
                let result = require_vm(vm.as_ref()).and_then(|vm| {
                    let state = media.state()?;
                    let discovery = state.discover(vm)?;

                    Ok((state, discovery))
                });
                let _ = reply.send(result);
            }
            Command::EvaluateLogic {
                media_type,
                entity,
                reply,
            } => {
                let result = require_vm(vm.as_ref())
                    .and_then(|vm| vm.evaluate_logic(&media_type, entity.as_ref()));
                let _ = reply.send(result);
            }
            Command::ResolveWatch {
                paths,
                config_dir,
                dependencies,
                indexed,
                reply,
            } => {
                let result = require_vm(vm.as_ref()).and_then(|vm| {
                    media.resolve_watch(&paths, &config_dir, &dependencies, &indexed, vm)
                });
                let _ = reply.send(result);
            }
            Command::ExecuteActions {
                name,
                targets,
                reply,
            } => {
                let results = match require_vm(vm.as_ref()) {
                    Ok(vm) => vm.execute_actions(&name, &targets),
                    Err(error) => {
                        // One error per target, so the caller marks every run
                        // instead of the first one only.
                        let message = error.to_string();
                        (0..targets.len())
                            .map(|_| Err(anyhow::anyhow!("{message}")))
                            .collect()
                    }
                };
                let _ = reply.send(results);
            }
        }
    }
}

/// The VM is present after the first successful `Reload`.
fn require_vm(vm: Option<&MediaVm>) -> Result<&MediaVm> {
    vm.context("the Lua VM is not loaded yet")
}
