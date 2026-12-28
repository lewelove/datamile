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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use datamile_domain::{
    ActionInput, ConfigSnapshot, Discovery, EvaluationRequest, MediaEngine, MediaState,
    MediaVm, MpdHost, ParsedEntity, WatchOutcome, evaluate_on_vm,
};
use datamile_lock::EntityKey;
use datamile_logic::{BytecodeChunk, EvaluatedEntity, LogicEngine, ReadChunkJob};
use tokio::sync::{mpsc, oneshot};

/// How many commands may wait while the actor serves one.
const COMMAND_QUEUE: usize = 16;

/// One request the VM thread serves.
enum Command {
    Reload {
        reply: oneshot::Sender<Result<ConfigSnapshot>>,
    },
    PrepareReload {
        reply: oneshot::Sender<Result<(u64, ConfigSnapshot)>>,
    },
    BuildReadChunksPending {
        token: u64,
        jobs: Vec<ReadChunkJob>,
        reply: oneshot::Sender<Result<HashMap<u32, BTreeMap<String, BytecodeChunk>>>>,
    },
    EvaluateLogicBatchPending {
        token: u64,
        requests: Vec<EvaluationRequest>,
        reply: oneshot::Sender<Result<Vec<Result<EvaluatedEntity>>>>,
    },
    EvaluateFacetValuesPending {
        token: u64,
        observed: HashMap<String, Vec<String>>,
        reply: oneshot::Sender<Result<HashMap<String, Vec<String>>>>,
    },
    CommitReload {
        token: u64,
        reply: oneshot::Sender<Result<()>>,
    },
    AbortReload {
        token: u64,
        reply: oneshot::Sender<()>,
    },
    Discover {
        reply: oneshot::Sender<Result<(MediaState, Discovery)>>,
    },
    EvaluateLogic {
        media_type: String,
        read_chunks: Arc<BTreeMap<String, BytecodeChunk>>,
        reply: oneshot::Sender<Result<EvaluatedEntity>>,
    },
    EvaluateLogicBatch {
        requests: Vec<EvaluationRequest>,
        reply: oneshot::Sender<Result<Vec<Result<EvaluatedEntity>>>>,
    },
    EvaluateFacetValues {
        observed: HashMap<String, Vec<String>>,
        reply: oneshot::Sender<Result<HashMap<String, Vec<String>>>>,
    },
    ResolveWatch {
        paths: Vec<PathBuf>,
        config_dir: PathBuf,
        dependencies: HashSet<PathBuf>,
        indexed: BTreeSet<EntityKey>,
        reply: oneshot::Sender<Result<WatchOutcome>>,
    },
    ScanLocks {
        reply: oneshot::Sender<Result<Vec<ParsedEntity>>>,
    },
    ExecuteAction {
        name: String,
        input: ActionInput,
        reply: oneshot::Sender<Result<()>>,
    },
}

/// A handle to the VM thread.
///
/// Every method blocks the calling thread until the VM thread answers, so call
/// them from `spawn_blocking` and never straight from an async task.
#[derive(Clone)]
pub struct LuaActor {
    tx: mpsc::Sender<Command>,
    mpd_host: MpdHostSlot,
}

type MpdHostSlot = Arc<RwLock<Option<Arc<dyn MpdHost>>>>;

impl LuaActor {
    /// Starts the one VM thread for `media`.
    pub fn start(media: Arc<MediaEngine>) -> Result<Self> {
        let (tx, rx) = mpsc::channel(COMMAND_QUEUE);
        let mpd_host: MpdHostSlot = Arc::new(RwLock::new(None));
        let thread_host = Arc::clone(&mpd_host);

        std::thread::Builder::new()
            .name("datamile-lua".to_string())
            .spawn(move || run_actor(&media, rx, thread_host))
            .context("the Lua actor thread did not start")?;

        Ok(Self { tx, mpd_host })
    }

    /// Re-reads the config and swaps the VM.
    pub fn reload(&self) -> Result<ConfigSnapshot> {
        self.call(|reply| Command::Reload { reply })?
    }

    /// Loads a new VM and keeps it off to the side until [`Self::commit_reload`].
    pub fn prepare_reload(&self) -> Result<(u64, ConfigSnapshot)> {
        self.call(|reply| Command::PrepareReload { reply })?
    }

    /// Builds read chunks on one prepared reload VM.
    pub fn build_read_chunks_pending(
        &self,
        token: u64,
        jobs: Vec<ReadChunkJob>,
    ) -> Result<HashMap<u32, BTreeMap<String, BytecodeChunk>>> {
        self.call(|reply| Command::BuildReadChunksPending { token, jobs, reply })?
    }

    /// Evaluates one batch on one prepared reload VM.
    pub fn evaluate_logic_batch_pending(
        &self,
        token: u64,
        requests: Vec<EvaluationRequest>,
    ) -> Result<Vec<Result<EvaluatedEntity>>> {
        self.call(|reply| Command::EvaluateLogicBatchPending {
            token,
            requests,
            reply,
        })?
    }

    /// Orders every Facet's observed values on one prepared reload VM.
    pub fn evaluate_facet_values_pending(
        &self,
        token: u64,
        observed: &HashMap<String, Vec<String>>,
    ) -> Result<HashMap<String, Vec<String>>> {
        self.call(|reply| Command::EvaluateFacetValuesPending {
            token,
            observed: observed.clone(),
            reply,
        })?
    }

    /// Applies the prepared VM's facet value order to the index.
    pub(crate) fn apply_facet_values_pending(
        &self,
        token: u64,
        logic: &mut LogicEngine,
    ) -> Result<()> {
        let observed = logic.observed_facet_values();
        let ordered = self.evaluate_facet_values_pending(token, &observed)?;
        logic.set_facet_values(ordered);
        Ok(())
    }

    /// Installs the prepared media state and swaps the prepared VM in.
    pub fn commit_reload(&self, token: u64) -> Result<()> {
        self.call(|reply| Command::CommitReload { token, reply })?
    }

    /// Drops one prepared reload without changing the active state.
    pub fn abort_reload(&self, token: u64) {
        let _ = self.call(|reply| Command::AbortReload { token, reply });
    }

    /// Runs discovery over the loaded schema.
    ///
    /// The state comes back with the roots, so the caller compiles them
    /// against the same snapshot a reload could not swap in between.
    pub fn discover(&self) -> Result<(MediaState, Discovery)> {
        self.call(|reply| Command::Discover { reply })?
    }

    /// Evaluates the logic hooks for one entity from its read chunks.
    pub fn evaluate_logic(
        &self,
        media_type: &str,
        read_chunks: Arc<BTreeMap<String, BytecodeChunk>>,
    ) -> Result<EvaluatedEntity> {
        self.call(|reply| Command::EvaluateLogic {
            media_type: media_type.to_string(),
            read_chunks,
            reply,
        })?
    }

    /// Reads every lock file on disk and builds its Entity record and chunks.
    pub fn scan_locks(&self) -> Result<Vec<ParsedEntity>> {
        self.call(|reply| Command::ScanLocks { reply })?
    }

    /// Evaluates one batch of stored locks on the warm VM in one command.
    ///
    /// The caller gets one result per request, in the same order. This keeps a
    /// small full-index pass from paying one channel round-trip per entity.
    pub fn evaluate_logic_batch(
        &self,
        requests: Vec<EvaluationRequest>,
    ) -> Result<Vec<Result<EvaluatedEntity>>> {
        self.call(|reply| Command::EvaluateLogicBatch { requests, reply })?
    }

    /// Runs each Facet `values` hook once for a pass on the actor VM.
    pub fn evaluate_facet_values(
        &self,
        observed: &HashMap<String, Vec<String>>,
    ) -> Result<HashMap<String, Vec<String>>> {
        self.call(|reply| Command::EvaluateFacetValues {
            observed: observed.clone(),
            reply,
        })?
    }

    /// Orders every Facet's observed values on the engine.
    pub(crate) fn apply_facet_values(&self, logic: &mut LogicEngine) -> Result<()> {
        let observed = logic.observed_facet_values();
        let ordered = self.evaluate_facet_values(&observed)?;
        logic.set_facet_values(ordered);
        Ok(())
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

    /// Runs one action once over every target in `input`.
    ///
    /// Blocks the calling thread, so call it from a blocking task.
    pub fn execute_action(&self, name: &str, input: ActionInput) -> Result<()> {
        self.call(|reply| Command::ExecuteAction {
            name: name.to_string(),
            input,
            reply,
        })?
    }

    /// Sets the MPD host that `d.mpd` uses on this actor.
    pub fn set_mpd_host(&self, host: Arc<dyn MpdHost>) -> Result<()> {
        let mut slot = self
            .mpd_host
            .write()
            .map_err(|_| anyhow::anyhow!("the MPD host lock is poisoned"))?;
        *slot = Some(host);
        Ok(())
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

/// One prepared VM and media state waiting for the reload commit.
struct PendingReload {
    token: u64,
    vm: MediaVm,
    state: MediaState,
}

/// The VM and the one prepared reload that the actor thread owns.
struct ActorState {
    vm: Option<MediaVm>,
    pending: Option<PendingReload>,
    next_token: u64,
    mpd_host: MpdHostSlot,
}

impl ActorState {
    fn new(mpd_host: MpdHostSlot) -> Self {
        Self {
            vm: None,
            pending: None,
            next_token: 1,
            mpd_host,
        }
    }

    /// Re-reads the config and swaps the VM immediately.
    fn reload(&mut self, media: &MediaEngine) -> Result<ConfigSnapshot> {
        let (snapshot, new_vm) = media.load()?;
        self.vm = Some(new_vm);

        Ok(snapshot)
    }

    /// Loads a new VM and keeps it off to the side.
    fn prepare(&mut self, media: &MediaEngine) -> Result<(u64, ConfigSnapshot)> {
        if self.pending.is_some() {
            return Err(anyhow::anyhow!("a config reload is already prepared"));
        }

        let (snapshot, new_vm) = media.prepare_load()?;
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        self.pending = Some(PendingReload {
            token,
            vm: new_vm,
            state: snapshot.state.clone(),
        });

        Ok((token, snapshot))
    }

    /// Returns the pending VM when its token matches.
    fn pending_vm(&self, token: u64) -> Result<&MediaVm> {
        let Some(pending) = self.pending.as_ref() else {
            return Err(anyhow::anyhow!("no prepared reload is waiting"));
        };
        if pending.token != token {
            return Err(anyhow::anyhow!("the prepared reload token does not match"));
        }

        Ok(&pending.vm)
    }

    /// Installs the prepared media state and swaps the prepared VM in.
    fn commit(&mut self, media: &MediaEngine, token: u64) -> Result<()> {
        match self.pending.take() {
            Some(prepared) if prepared.token == token => {
                media.install_state(&prepared.state)?;
                self.vm = Some(prepared.vm);
                Ok(())
            }
            Some(prepared) => {
                self.pending = Some(prepared);
                Err(anyhow::anyhow!("the prepared reload token does not match"))
            }
            None => Err(anyhow::anyhow!("no prepared reload is waiting")),
        }
    }

    /// Drops one prepared reload without changing the active state.
    fn abort(&mut self, token: u64) {
        if self
            .pending
            .as_ref()
            .is_some_and(|prepared| prepared.token == token)
        {
            self.pending = None;
        }
    }
}

/// Builds read chunks on one VM.
fn build_chunks(
    vm: &MediaVm,
    jobs: Vec<ReadChunkJob>,
) -> Result<HashMap<u32, BTreeMap<String, BytecodeChunk>>> {
    let mut built = HashMap::new();
    for job in jobs {
        let chunks = vm.build_read_chunks(&job.media_type, &job.raw_json, &job.reads)?;
        built.insert(job.uid, chunks);
    }

    Ok(built)
}

/// The actor loop: one VM, one command at a time.
fn run_actor(
    media: &MediaEngine,
    mut rx: mpsc::Receiver<Command>,
    mpd_host: MpdHostSlot,
) {
    let mut state = ActorState::new(mpd_host);

    while let Some(command) = rx.blocking_recv() {
        match command {
            Command::Reload { reply } => {
                let _ = reply.send(state.reload(media));
            }
            Command::PrepareReload { reply } => {
                let _ = reply.send(state.prepare(media));
            }
            Command::BuildReadChunksPending { token, jobs, reply } => {
                let result = state
                    .pending_vm(token)
                    .and_then(|vm| build_chunks(vm, jobs));
                let _ = reply.send(result);
            }
            Command::EvaluateLogicBatchPending {
                token,
                requests,
                reply,
            } => {
                let result = state
                    .pending_vm(token)
                    .map(|vm| evaluate_on_vm(vm, &requests));
                let _ = reply.send(result);
            }
            Command::EvaluateFacetValuesPending {
                token,
                observed,
                reply,
            } => {
                let result = state
                    .pending_vm(token)
                    .and_then(|vm| vm.evaluate_facet_values(&observed));
                let _ = reply.send(result);
            }
            Command::CommitReload { token, reply } => {
                let _ = reply.send(state.commit(media, token));
            }
            Command::AbortReload { token, reply } => {
                state.abort(token);
                let _ = reply.send(());
            }
            other => handle_command(&mut state, media, other),
        }
    }
}

/// Serves one command that reads or writes the active VM.
fn handle_command(state: &mut ActorState, media: &MediaEngine, command: Command) {
    match command {
        Command::Discover { reply } => {
            let result = require_vm(state.vm.as_ref()).and_then(|vm| {
                let state = media.state()?;
                let discovery = state.discover(vm)?;

                Ok((state, discovery))
            });
            let _ = reply.send(result);
        }
        Command::EvaluateLogic {
            media_type,
            read_chunks,
            reply,
        } => {
            let result = require_vm(state.vm.as_ref())
                .and_then(|vm| vm.evaluate_logic_chunks(&media_type, &read_chunks));
            let _ = reply.send(result);
        }
        Command::EvaluateLogicBatch { requests, reply } => {
            let result =
                require_vm(state.vm.as_ref()).map(|vm| evaluate_on_vm(vm, &requests));
            let _ = reply.send(result);
        }
        Command::EvaluateFacetValues { observed, reply } => {
            let result = require_vm(state.vm.as_ref())
                .and_then(|vm| vm.evaluate_facet_values(&observed));
            let _ = reply.send(result);
        }
        Command::ResolveWatch {
            paths,
            config_dir,
            dependencies,
            indexed,
            reply,
        } => {
            let result = require_vm(state.vm.as_ref()).and_then(|vm| {
                media.resolve_watch(&paths, &config_dir, &dependencies, &indexed, vm)
            });
            let _ = reply.send(result);
        }
        Command::ScanLocks { reply } => {
            let result = require_vm(state.vm.as_ref())
                .and_then(|vm| media.scan_locks(vm).map(Iterator::collect));
            let _ = reply.send(result);
        }
        Command::ExecuteAction { name, input, reply } => {
            let host = if let Ok(host) = state.mpd_host.read() {
                host.clone()
            } else {
                let _ = reply.send(Err(anyhow::anyhow!("the MPD host lock is poisoned")));
                return;
            };
            let result = require_vm(state.vm.as_ref()).and_then(|vm| {
                let config_dir = media.state()?.config_dir().to_path_buf();
                vm.execute_action_with_host(&name, &input, host.as_ref(), &config_dir)
            });
            let _ = reply.send(result);
        }
        Command::Reload { .. }
        | Command::PrepareReload { .. }
        | Command::BuildReadChunksPending { .. }
        | Command::EvaluateLogicBatchPending { .. }
        | Command::EvaluateFacetValuesPending { .. }
        | Command::CommitReload { .. }
        | Command::AbortReload { .. } => {
            unreachable!("reload commands are handled by the actor loop")
        }
    }
}

/// The VM is present after the first successful `Reload`.
fn require_vm(vm: Option<&MediaVm>) -> Result<&MediaVm> {
    vm.context("the Lua VM is not loaded yet")
}
