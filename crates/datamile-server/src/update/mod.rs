//! The daemon update queue: the wire request, the coalescing queue, the ingest
//! into the entity index and the per-type payload the server broadcasts.
//!
//! The media engine runs one synchronous pass and returns records. Everything
//! that needs the entity index, an async stream or a WebSocket payload lives
//! here.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Result, anyhow};
use datamile_domain::{
    ForceMode, LogSink, ParsedEntity, PassOutcome, PassResult, RootChange, UpdateEvent,
    UpdateScope, UpdateSink, validate_jobs,
};
use datamile_lock::EntityKey;
use datamile_logic::{EvaluatedEntity, LogicEngine};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::Sender;
use tokio::sync::oneshot;

use crate::lua_actor::LuaActor;
use crate::state::ServerState;

#[cfg(test)]
mod tests;

/// One update request, as the HTTP API and the CLI send it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub jobs: Option<i64>,
}

/// What one caller must broadcast after a pass.
#[derive(Default)]
pub(crate) struct UpdateOutcome {
    pub(crate) result: PassResult,
    pub(crate) updates: Vec<MediaUpdate>,
    pub(crate) logic_changed: bool,
}

/// One media type's changed Entity ids, ready for the `MEDIA_UPDATE` payload.
pub(crate) struct MediaUpdate {
    pub(crate) media_type: String,
    pub(crate) changed: Vec<String>,
    pub(crate) removed: Vec<String>,
}

/// Forwards serialized events to one HTTP client. The queue is bounded: a
/// client that cannot keep up is unregistered and its stream ends.
pub(crate) struct StreamSink {
    tx: Mutex<Option<Sender<String>>>,
}

impl StreamSink {
    #[must_use]
    pub(crate) const fn new(tx: Sender<String>) -> Self {
        Self {
            tx: Mutex::new(Some(tx)),
        }
    }
}

impl UpdateSink for StreamSink {
    fn event(&self, event: &UpdateEvent) {
        let Ok(mut guard) = self.tx.lock() else {
            return;
        };
        let Some(tx) = guard.as_ref() else {
            return;
        };

        let Ok(line) = serde_json::to_string(event) else {
            return;
        };

        if tx.try_send(line).is_err() {
            // Full or closed: unregister so the stream ends instead of lying.
            *guard = None;
        }
    }
}

/// A sink made of sinks: one event reaches the journal and every attached
/// client without the pass knowing how many consumers there are.
pub(crate) struct CompositeSink {
    sinks: Vec<Arc<dyn UpdateSink>>,
}

impl CompositeSink {
    #[must_use]
    pub(crate) fn new(sinks: Vec<Arc<dyn UpdateSink>>) -> Self {
        Self { sinks }
    }
}

impl UpdateSink for CompositeSink {
    fn event(&self, event: &UpdateEvent) {
        for sink in &self.sinks {
            sink.event(event);
        }
    }
}

/// The queue state: whether a pass runs now and which request waits behind it.
#[derive(Default)]
struct UpdateState {
    is_running: bool,
    pending: Option<PendingUpdate>,
}

impl UpdateState {
    /// Starts the pass, or merges `pending` into the one already waiting.
    ///
    /// `None` means the request queued, so the caller must not run a pass.
    fn begin(&mut self, pending: PendingUpdate) -> Option<PendingUpdate> {
        if !self.is_running {
            self.is_running = true;
            return Some(pending);
        }

        if let Some(queued) = self.pending.as_mut() {
            queued.merge(pending);
        } else {
            self.pending = Some(pending);
        }

        None
    }

    /// Takes the request that queued behind the finished pass, or marks the
    /// queue idle.
    fn finish(&mut self) -> Option<PendingUpdate> {
        if let Some(pending) = self.pending.take() {
            return Some(pending);
        }

        self.is_running = false;
        None
    }

    /// Marks the queue idle after a failed pass and returns what queued.
    fn fail(&mut self) -> Option<PendingUpdate> {
        self.is_running = false;
        self.pending.take()
    }
}

/// The one pass slot, with its lock inside.
///
/// The update pass in this module is the only caller. The mutex and its poison
/// rule stay here, the same way `ImageTaskRegistry` owns its task map.
#[derive(Default)]
pub(crate) struct UpdateQueue(Mutex<UpdateState>);

impl UpdateQueue {
    /// Starts the pass, or merges the request into the one already waiting.
    ///
    /// `Ok(None)` means the request queued, so the caller must not run a pass.
    pub(crate) fn begin(&self, pending: PendingUpdate) -> Result<Option<PendingUpdate>> {
        Ok(self.state()?.begin(pending))
    }

    /// Takes the request that queued behind the finished pass, or marks the
    /// queue idle.
    pub(crate) fn finish(&self) -> Result<Option<PendingUpdate>> {
        Ok(self.state()?.finish())
    }

    /// Marks the queue idle after a failed pass and returns what queued.
    pub(crate) fn fail(&self) -> Result<Option<PendingUpdate>> {
        Ok(self.state()?.fail())
    }

    /// One place for the poison rule: a panicked pass left the slot unclear,
    /// so the caller reports it instead of guessing.
    fn state(&self) -> Result<MutexGuard<'_, UpdateState>> {
        self.0
            .lock()
            .map_err(|_| anyhow!("update queue lock is poisoned"))
    }
}

/// One control update waiting for a pass start to check its generation.
pub(crate) struct PendingControlUpdate {
    pub(crate) force: bool,
    pub(crate) jobs: Option<usize>,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) event_tx: Sender<String>,
    pub(crate) reply: oneshot::Sender<Result<(), String>>,
}

pub(crate) struct PendingUpdate {
    /// The merged scope of requests that need no pass-start check.
    scope: Option<UpdateScope>,
    force: bool,
    jobs: Option<usize>,
    /// One serialized event stream per attached client.
    event_txs: Vec<Sender<String>>,
    /// Control requests checked under the commit gate at pass start.
    controls: Vec<PendingControlUpdate>,
}

impl PendingUpdate {
    fn new_base(
        scope: UpdateScope,
        force: ForceMode,
        jobs: Option<usize>,
        event_txs: Vec<Sender<String>>,
    ) -> Self {
        Self {
            scope: Some(scope),
            force: force == ForceMode::Force,
            jobs,
            event_txs,
            controls: Vec::new(),
        }
    }

    pub(crate) fn new_control(control: PendingControlUpdate) -> Self {
        Self {
            scope: None,
            force: false,
            jobs: None,
            event_txs: Vec::new(),
            controls: vec![control],
        }
    }

    /// Folds a request that arrived during the pass into this one.
    fn merge(&mut self, next: Self) {
        self.scope = match (self.scope.take(), next.scope) {
            (Some(mut left), Some(right)) => {
                left.merge(right);
                Some(left)
            }
            (Some(left), None) => Some(left),
            (None, right) => right,
        };
        self.force |= next.force;
        self.jobs = next.jobs.or(self.jobs);
        self.event_txs.extend(next.event_txs);
        self.controls.extend(next.controls);
    }
}

/// The checked pass input after control requests contribute or fail.
struct PreparedUpdate {
    scope: UpdateScope,
    force: bool,
    jobs: Option<usize>,
    event_txs: Vec<Sender<String>>,
}

/// One media type's changed Entity ids and the ids that left the index.
#[derive(Default)]
pub(crate) struct TypeChanges {
    changed: Vec<String>,
    removed: Vec<String>,
}

/// Every media type's changes for one pass.
pub(crate) type PerTypeUpdates = HashMap<String, TypeChanges>;

/// One entity that compiled but never entered the entity index.
pub(crate) struct Refused {
    key: EntityKey,
    /// The bucket the pass already counted it in.
    was: RootChange,
    error: String,
}

/// What one ingest pass changed in the entity index.
pub(crate) struct IngestResult {
    pub(crate) per_type: PerTypeUpdates,
    pub(crate) refused: Vec<Refused>,
    pub(crate) logic_changed: bool,
}

/// What indexing one parsed entity produced.
pub(crate) struct Indexed {
    key: EntityKey,
    id: String,
    media_type: String,
    pub(crate) error: Option<anyhow::Error>,
}

/// The index key of one parsed entity.
fn parsed_key(parsed: &ParsedEntity) -> EntityKey {
    EntityKey {
        media_type: parsed.entity.media_type.clone(),
        dir: parsed.entity.path.clone(),
    }
}

/// Evaluates one entity's logic hooks on the actor's VM and upserts it.
///
/// A failing hook leaves the entity unfiltered instead of dropping it.
pub(crate) fn index_entity(
    logic: &mut LogicEngine,
    actor: &LuaActor,
    parsed: ParsedEntity,
) -> Indexed {
    let eval = actor
        .evaluate_logic(
            &parsed.entity.media_type,
            Arc::clone(&parsed.entity.chunks.reads),
        )
        .unwrap_or_else(|error| {
            log::error!(
                "Logic evaluation failed for {}: {error}",
                parsed.entity.media_type
            );
            EvaluatedEntity::default()
        });

    index_entity_with(logic, parsed, eval)
}

/// Upserts one parsed entity with a logic evaluation the caller computed.
///
/// A failing upsert is logged and returned, so the caller can report it.
pub(crate) fn index_entity_with(
    logic: &mut LogicEngine,
    parsed: ParsedEntity,
    eval: EvaluatedEntity,
) -> Indexed {
    let key = parsed_key(&parsed);
    let id = parsed.entity.id.clone();
    let media_type = parsed.entity.media_type.clone();

    let error = logic
        .upsert_entity(parsed.entity, parsed.images, eval)
        .err();
    if let Some(error) = &error {
        log::error!("Failed to index {}: {error}", key.dir.display());
    }

    Indexed {
        key,
        id,
        media_type,
        error,
    }
}

/// Runs one scope through the single serialized queue.
pub(crate) async fn run_scope_update(
    state: &Arc<ServerState>,
    scope: UpdateScope,
    force: ForceMode,
    jobs: Option<i64>,
    event_txs: Vec<Sender<String>>,
) -> Result<UpdateOutcome> {
    let jobs = match validate_jobs(jobs) {
        Ok(jobs) => jobs,
        Err(message) => {
            send_failure_lines(&event_txs, &message).await;
            return Err(anyhow!(message));
        }
    };

    let pending = PendingUpdate::new_base(scope, force, jobs, event_txs);

    let Some(started) = state.update_queue.begin(pending)? else {
        return Ok(UpdateOutcome::default());
    };

    run_queue_loop(state, started).await
}

/// Submits one checked control request to the queue.
///
/// When the queue is idle this starts a background pass loop. The caller keeps
/// its reply and event receivers until the pass starts or fails.
pub(crate) fn submit_control_update(
    state: &Arc<ServerState>,
    control: PendingControlUpdate,
) -> Result<()> {
    let pending = PendingUpdate::new_control(control);
    let Some(started) = state.update_queue.begin(pending)? else {
        return Ok(());
    };

    let state = Arc::clone(state);
    tokio::spawn(async move {
        if let Err(error) = run_queue_loop(&state, started).await {
            log::error!("Control update pass failed: {error}");
        }
    });

    Ok(())
}

/// Runs every pass the queue hands back, validating control requests under
/// the commit gate read side held for the pass life.
async fn run_queue_loop(
    state: &Arc<ServerState>,
    mut pending: PendingUpdate,
) -> Result<UpdateOutcome> {
    let _work = state.track_work();
    let mut combined = UpdateOutcome::default();

    loop {
        let gate = state.commit_read().await;
        let Some(prepared) = prepare_pending(state, pending).await else {
            drop(gate);
            let Some(next) = state.update_queue.finish()? else {
                break;
            };
            pending = next;
            continue;
        };
        let stream_txs = prepared.event_txs.clone();
        let outcome = match run_update_pass(state, prepared).await {
            Ok(outcome) => outcome,
            Err(error) => {
                drop(gate);
                send_failure_lines(&stream_txs, &error.to_string()).await;
                match state.update_queue.fail() {
                    Ok(Some(queued)) => fail_queued(queued, &error),
                    Ok(None) => {}
                    Err(lock) => log::error!("{lock}"),
                }
                return Err(error);
            }
        };
        state.broadcast_update(&outcome).await;
        combined.result = outcome.result;
        combined.updates.extend(outcome.updates);
        combined.logic_changed |= outcome.logic_changed;
        drop(gate);

        let Some(next) = state.update_queue.finish()? else {
            break;
        };
        pending = next;
    }

    Ok(combined)
}

/// Checks each pending control request under the commit gate read side.
///
/// Failed requests receive one error reply and contribute nothing. Returns
/// `None` when no request contributes and no pass should run.
async fn prepare_pending(
    state: &Arc<ServerState>,
    pending: PendingUpdate,
) -> Option<PreparedUpdate> {
    let PendingUpdate {
        mut scope,
        mut force,
        mut jobs,
        mut event_txs,
        controls,
    } = pending;

    if controls.is_empty() {
        return scope.map(|scope| PreparedUpdate {
            scope,
            force,
            jobs,
            event_txs,
        });
    }

    let reload_error = state.reload_error().await;
    let committed_path = state.config_snapshot().await.state.config_path.clone();

    for control in controls {
        let failure = if let Some(error) = &reload_error {
            Some(format!("reload_error: {error}"))
        } else if let Some(request_path) = &control.config_path
            && request_path != &committed_path
        {
            Some(format!(
                "config_path mismatch: daemon {}, request {}",
                committed_path.display(),
                request_path.display()
            ))
        } else {
            None
        };

        if let Some(message) = failure {
            let _ = control.reply.send(Err(message));
            continue;
        }
        if control.reply.send(Ok(())).is_err() {
            continue;
        }

        scope = Some(UpdateScope::All);
        force |= control.force;
        if let Some(value) = control.jobs {
            jobs = Some(value);
        }
        event_txs.push(control.event_tx);
    }

    scope.map(|scope| PreparedUpdate {
        scope,
        force,
        jobs,
        event_txs,
    })
}

async fn send_failure_lines(event_txs: &[Sender<String>], error: &str) {
    let lines = crate::state::start_failure_lines(error);
    for tx in event_txs {
        for line in &lines {
            let _ = tx.send(line.clone()).await;
        }
    }
}

/// Runs one pass and ingests its records.
async fn run_update_pass(
    state: &Arc<ServerState>,
    pending: PreparedUpdate,
) -> Result<UpdateOutcome> {
    let PreparedUpdate {
        scope,
        force,
        jobs,
        event_txs,
    } = pending;

    // The journal always runs; each attached client adds one bounded stream.
    // The pass and the ingest both report through it, so it outlives the pass.
    let sinks: Arc<CompositeSink> = Arc::new(CompositeSink::new(
        std::iter::once(Arc::new(LogSink) as Arc<dyn UpdateSink>)
            .chain(
                event_txs
                    .into_iter()
                    .map(|tx| Arc::new(StreamSink::new(tx)) as Arc<dyn UpdateSink>),
            )
            .collect(),
    ));

    // Discovery runs on the actor's VM. The compile pool keeps its own
    // per-worker VMs, so a slow compile never blocks an action.
    let state_for_pass = Arc::clone(state);
    let pass_sinks = Arc::clone(&sinks);
    let outcome = tokio::task::spawn_blocking(move || {
        state_for_pass.discover_and_compile(
            &scope,
            ForceMode::from(force),
            jobs,
            &*pass_sinks,
        )
    })
    .await??;

    let state_for_ingest = Arc::clone(state);
    let (ingested, outcome) = tokio::task::spawn_blocking(move || {
        match state_for_ingest.ingest(&outcome) {
            Ok(ingested) => (ingested, outcome),
            // A broken ingest is every compiled entity's failure, so the retry
            // rule drops all of their state entries.
            Err(e) => {
                let refused = refuse_all(&outcome, &e.to_string());
                (
                    IngestResult {
                        per_type: PerTypeUpdates::new(),
                        refused,
                        logic_changed: false,
                    },
                    outcome,
                )
            }
        }
    })
    .await?;

    let mut result = outcome.result;
    report_refused(state, &ingested.refused, &*sinks, &mut result);

    let mut updates = Vec::new();
    for (media_type, changes) in ingested.per_type {
        if changes.changed.is_empty() && changes.removed.is_empty() {
            continue;
        }
        updates.push(MediaUpdate {
            media_type,
            changed: changes.changed,
            removed: changes.removed,
        });
    }

    sinks.event(&finished_event(&result));

    Ok(UpdateOutcome {
        result,
        updates,
        logic_changed: ingested.logic_changed,
    })
}

/// Ingests the compiled locks and returns every entity the index refused with
/// the reason. A refused entity never reaches the index, so the caller must
/// report it and make the next pass compile it again.
///
/// A path conflict fails the whole pass and keeps the previous index: the work
/// runs on a clone and is swapped in only when every entity is accepted.
pub(crate) fn ingest_outcome(
    logic: &mut LogicEngine,
    actor: &LuaActor,
    outcome: &PassOutcome,
    parsed: impl Iterator<Item = ParsedEntity>,
) -> Result<IngestResult> {
    let mut next = logic.clone();
    let mut per_type = PerTypeUpdates::new();
    let mut refused = Vec::new();

    for key in &outcome.removed {
        if let Some(id) = next.remove_entity_by_type_and_path(&key.media_type, &key.dir) {
            per_type
                .entry(key.media_type.clone())
                .or_default()
                .removed
                .push(id);
        }
    }

    for parsed in parsed {
        let was = outcome.classification(&parsed_key(&parsed));
        let Indexed {
            key,
            id,
            media_type,
            error,
        } = index_entity(&mut next, actor, parsed);

        if let Some(error) = error {
            if error
                .downcast_ref::<datamile_logic::PathConflict>()
                .is_some()
            {
                return Err(error);
            }
            refused.push(Refused {
                key,
                was,
                error: error.to_string(),
            });
            continue;
        }

        // The index always takes the fresh data; only a changed lock is worth
        // telling clients about.
        if !outcome.changed.contains(&key) {
            continue;
        }

        let entry = per_type.entry(media_type.clone()).or_default();
        entry.changed.push(id);
    }

    let old_values: HashMap<String, Vec<String>> = next
        .manifest
        .facets
        .iter()
        .map(|(name, def)| (name.clone(), def.values.clone()))
        .collect();
    actor.apply_facet_values(&mut next)?;
    let logic_changed = next
        .manifest
        .facets
        .iter()
        .any(|(name, def)| old_values.get(name) != Some(&def.values));
    next.build_cache();
    *logic = next;

    Ok(IngestResult {
        per_type,
        refused,
        logic_changed,
    })
}

/// Ends every stream that queued behind the failed pass. Without this, a
/// second `POST /api/update` would wait forever for a `Finished` line.
fn fail_queued(pending: PendingUpdate, error: &anyhow::Error) {
    let mut event_txs = pending.event_txs;
    for control in pending.controls {
        let _ = control.reply.send(Ok(()));
        event_txs.push(control.event_tx);
    }
    let sinks: Vec<Arc<dyn UpdateSink>> = event_txs
        .into_iter()
        .map(|tx| Arc::new(StreamSink::new(tx)) as Arc<dyn UpdateSink>)
        .collect();
    let sink = CompositeSink::new(sinks);

    sink.event(&UpdateEvent::Failed {
        media_type: "-".to_string(),
        dir: None,
        error: error.to_string(),
    });
    let result = PassResult {
        failed: 1,
        ..PassResult::default()
    };
    sink.event(&finished_event(&result));
}

/// The line that closes a stream and gives the CLI its exit status.
fn finished_event(result: &PassResult) -> UpdateEvent {
    UpdateEvent::Finished {
        discovered: result.discovered,
        added: result.added,
        updated: result.updated,
        unchanged: result.unchanged,
        removed: result.removed,
        failed: result.failed,
    }
}

/// When the whole ingest fails, every compiled entity is refused for the same
/// reason.
fn refuse_all(outcome: &PassOutcome, error: &str) -> Vec<Refused> {
    outcome
        .compiled_keys()
        .map(|key| Refused {
            was: outcome.classification(&key),
            key,
            error: error.to_string(),
        })
        .collect()
}

/// Reports every entity the index refused, moves its count out of the bucket
/// the compile put it in, and drops its state entry so the next pass compiles it
/// again instead of trusting it as clean.
fn report_refused(
    state: &Arc<ServerState>,
    refused: &[Refused],
    sink: &dyn UpdateSink,
    result: &mut PassResult,
) {
    // One state write per media type, as the record step does.
    let mut to_drop: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    for refused in refused {
        to_drop
            .entry(refused.key.media_type.as_str())
            .or_default()
            .push(refused.key.dir.as_path());
    }
    let mut drop_errors: BTreeMap<&str, String> = BTreeMap::new();
    for (media_type, dirs) in to_drop {
        if let Err(e) = state.media.drop_state_entries(media_type, &dirs) {
            drop_errors.insert(media_type, e.to_string());
        }
    }

    for refused in refused {
        // A kept state entry would be trusted as clean, so a failed drop must
        // stay visible on the same line.
        let kept = drop_errors.get(refused.key.media_type.as_str());
        sink.event(&UpdateEvent::Failed {
            media_type: refused.key.media_type.clone(),
            dir: Some(refused.key.dir.clone()),
            error: kept.map_or_else(
                || refused.error.clone(),
                |e| format!("{}; its state entry is still there: {e}", refused.error),
            ),
        });
        result.failed += 1;

        // The compile already counted and announced it, so the stream shows an
        // `Added` line before this `Failed` one.
        // shortcut: outcome events fire during compile, before ingest. Upgrade
        // when the pass emits them after the record step instead.
        match refused.was {
            RootChange::Added => result.added = result.added.saturating_sub(1),
            RootChange::Updated => result.updated = result.updated.saturating_sub(1),
            RootChange::Unchanged => {
                result.unchanged = result.unchanged.saturating_sub(1);
            }
        }
    }
}
