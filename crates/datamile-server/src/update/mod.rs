//! The daemon update pass: the one pass slot, the callbacks, the Entity index
//! ingest, and the per-type payload the server broadcasts.
//!
//! The domain pass runs synchronously and reports every event through one
//! callback. This module owns the server-side work around it: waiting for the
//! pass slot, holding the commit gate, logging and forwarding events, and
//! indexing the compiled records.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};
use datamile_domain::update::{emit_finished, emit_whole_pass_failure};
use datamile_domain::{
    ForceMode, ParsedEntity, PassCompletion, PassOutcome, PassResult, UpdateEvent,
    UpdateScope, encode_line, log_event,
};
use datamile_fs::lock_mutex;
use datamile_lock::EntityKey;
use datamile_logic::{EvaluatedEntity, LogicEngine};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::lua_actor::LuaActor;
use crate::state::ServerState;

#[cfg(test)]
mod tests;

/// What one caller must broadcast after a pass.
#[derive(Default)]
pub(crate) struct UpdateOutcome {
    pub(crate) updates: Vec<MediaUpdate>,
    pub(crate) logic_changed: bool,
}

/// One media type's changed Entity ids, ready for the `MEDIA_UPDATE` payload.
pub(crate) struct MediaUpdate {
    pub(crate) media_type: String,
    pub(crate) changed: Vec<String>,
    pub(crate) removed: Vec<String>,
}

/// One control event stream. The pass sends into an unbounded queue so a live
/// reader never loses events when the pass emits faster than the writer sends.
/// A closed receiver detaches the stream so the pass keeps logging.
struct ControlStream {
    tx: Mutex<Option<UnboundedSender<String>>>,
}

impl ControlStream {
    fn new(tx: UnboundedSender<String>) -> Self {
        Self {
            tx: Mutex::new(Some(tx)),
        }
    }

    fn send(&self, event: &UpdateEvent) {
        let mut slot = lock_mutex(&self.tx, "control update stream");
        let Some(tx) = slot.as_ref() else {
            return;
        };

        if tx.send(encode_line(event)).is_err() {
            *slot = None;
        }
    }
}

/// The destination set for one pass: the daemon log, plus an optional control
/// stream.
struct PassConsumer {
    stream: Option<ControlStream>,
}

impl PassConsumer {
    fn logged() -> Self {
        Self { stream: None }
    }

    fn control(tx: UnboundedSender<String>) -> Self {
        Self {
            stream: Some(ControlStream::new(tx)),
        }
    }

    fn event(&self, event: &UpdateEvent) {
        log_event(event);
        if let Some(stream) = &self.stream {
            stream.send(event);
        }
    }
}

/// The one signal that tells a control request whether a pass started or
/// failed before its first event.
struct StartSignal {
    sender: Mutex<Option<oneshot::Sender<std::result::Result<(), String>>>>,
}

impl StartSignal {
    fn new(sender: oneshot::Sender<std::result::Result<(), String>>) -> Self {
        Self {
            sender: Mutex::new(Some(sender)),
        }
    }

    fn resolve(&self, result: std::result::Result<(), String>) {
        let mut slot = lock_mutex(&self.sender, "control update start signal");
        if let Some(sender) = slot.take() {
            let _ = sender.send(result);
        }
    }
}

/// One checked control update passed to the pass slot.
pub(crate) struct ControlPassRequest {
    pub(crate) force: bool,
    pub(crate) jobs: Option<usize>,
    pub(crate) config_path: Option<PathBuf>,
}

/// One media type's changed Entity ids and the ids that left the index.
#[derive(Default)]
pub(crate) struct TypeChanges {
    changed: Vec<String>,
    removed: Vec<String>,
}

/// Every media type's changes for one pass.
pub(crate) type PerTypeUpdates = HashMap<String, TypeChanges>;

/// What the pass does with one failed Entity state entry.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StateEntryAction {
    Drop,
    Keep,
}

/// One Entity that compiled but failed its Logic evaluation or its index
/// upsert. A refused upsert drops the state entry so the next pass retries it.
pub(crate) struct EntityFailure {
    key: EntityKey,
    error: String,
    state_entry: StateEntryAction,
}

/// What one ingest pass changed in the entity index.
pub(crate) struct IngestResult {
    pub(crate) per_type: PerTypeUpdates,
    pub(crate) failures: Vec<EntityFailure>,
    pub(crate) logic_changed: bool,
    pub(crate) removed: usize,
    pub(crate) state_failed: usize,
}

/// One validated index update that has not swapped into the daemon yet.
///
/// The caller commits the pass state, then installs this Logic engine so the
/// state file and the active index never disagree about an accepted pass.
pub(crate) struct PreparedIngest {
    pub(crate) next: LogicEngine,
    pub(crate) result: IngestResult,
}

/// What indexing one parsed entity produced.
pub(crate) struct Indexed {
    key: EntityKey,
    id: String,
    media_type: String,
    pub(crate) error: Option<anyhow::Error>,
}

fn parsed_key(parsed: &ParsedEntity) -> EntityKey {
    EntityKey {
        media_type: parsed.entity.media_type.clone(),
        dir: parsed.entity.path.clone(),
    }
}

/// Upserts one parsed entity with a logic evaluation the caller computed.
///
/// A failed upsert is returned, so the caller can report it.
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

    Indexed {
        key,
        id,
        media_type,
        error,
    }
}

/// Evaluates one update Entity's Logic hooks and upserts it with the result.
///
/// A hook failure leaves the Entity with an empty evaluation and returns the
/// error text, so the pass can emit one `Failed` event for it.
fn index_update_entity(
    logic: &mut LogicEngine,
    actor: &LuaActor,
    parsed: ParsedEntity,
) -> (Indexed, Option<String>) {
    let (eval, logic_error) = match actor.evaluate_logic(
        &parsed.entity.media_type,
        Arc::clone(&parsed.entity.chunks.reads),
    ) {
        Ok(eval) => (eval, None),
        Err(error) => (EvaluatedEntity::default(), Some(error.to_string())),
    };

    (index_entity_with(logic, parsed, eval), logic_error)
}

/// Takes the update pass slot, then the commit gate read side.
///
/// Every pass takes these locks in this order, so a waiting pass never holds
/// the gate while it waits for the slot.
async fn hold_pass_slot(
    state: &Arc<ServerState>,
) -> (
    tokio::sync::OwnedMutexGuard<()>,
    tokio::sync::OwnedRwLockReadGuard<()>,
) {
    let slot = state.update_slot().await;
    let gate = state.commit_read().await;
    (slot, gate)
}

/// Runs one pass that logs only, waiting for the pass slot and holding the
/// commit gate read side for its whole life.
pub(crate) async fn run_logged_pass(
    state: &Arc<ServerState>,
    scope: UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
) -> Result<UpdateOutcome> {
    let _work = state.track_work();
    let (_slot, _gate) = hold_pass_slot(state).await;
    let consumer = Arc::new(PassConsumer::logged());

    let outcome = run_locked_pass(state, scope, force, jobs, consumer, None).await?;
    state.broadcast_update(&outcome).await;

    Ok(outcome)
}

/// Reports a failure that stops the pass before its first event.
fn fail_before_start(
    error: anyhow::Error,
    start: Option<&Arc<StartSignal>>,
) -> Result<UpdateOutcome> {
    if let Some(signal) = start {
        signal.resolve(Err(format!("{error:#}")));
    }
    Err(error)
}

/// Runs one pass under the pass slot and commit gate. The caller owns both.
async fn run_locked_pass(
    state: &Arc<ServerState>,
    scope: UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    consumer: Arc<PassConsumer>,
    start: Option<Arc<StartSignal>>,
) -> Result<UpdateOutcome> {
    let state_for_pass = Arc::clone(state);
    let consumer_for_pass = Arc::clone(&consumer);
    let start_for_pass = start.clone();

    let pass_result = tokio::task::spawn_blocking(move || {
        let on_event = |event: &UpdateEvent| {
            if let Some(signal) = &start_for_pass {
                signal.resolve(Ok(()));
            }
            consumer_for_pass.event(event);
        };

        state_for_pass.discover_and_compile(&scope, force, jobs, &on_event)
    })
    .await;

    let outcome = match pass_result {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => return fail_before_start(error, start.as_ref()),
        Err(error) => {
            let error = anyhow!("the update pass task failed: {error}");
            return fail_before_start(error, start.as_ref());
        }
    };
    if let Some(signal) = &start {
        signal.resolve(Ok(()));
    }

    let mut result = outcome.result;
    let mut updates = Vec::new();
    let mut logic_changed = false;
    let emit = |event: &UpdateEvent| consumer.event(event);

    if outcome.completion == PassCompletion::Complete {
        let state_for_ingest = Arc::clone(state);
        let consumer_for_ingest = Arc::clone(&consumer);
        let ingested = tokio::task::spawn_blocking(move || {
            let mut ingested = state_for_ingest.ingest(&outcome, &|event| {
                consumer_for_ingest.event(event);
            })?;
            drop_failed_state_entries(&state_for_ingest, &mut ingested.failures);
            Ok::<_, anyhow::Error>(ingested)
        })
        .await;
        match ingested {
            Ok(Ok(ingested)) => {
                result.removed += ingested.removed;
                result.failed += ingested.state_failed;
                report_failures(&ingested.failures, &consumer, &mut result);
                logic_changed = ingested.logic_changed;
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
            }
            Ok(Err(error)) => {
                emit_whole_pass_failure(&emit, &mut result, &format!("{error:#}"));
            }
            Err(error) => {
                emit_whole_pass_failure(
                    &emit,
                    &mut result,
                    &format!("the update ingest task failed: {error}"),
                );
            }
        }
    }

    emit_finished(&emit, &result);

    Ok(UpdateOutcome {
        updates,
        logic_changed,
    })
}

/// Spawns one checked control update on the pass slot.
///
/// The request waits for the slot, takes the commit gate read side, checks the
/// reload error and `config_path`, and then runs its own all-root pass.
pub(crate) fn spawn_control_update(
    state: &Arc<ServerState>,
    request: ControlPassRequest,
    events: UnboundedSender<String>,
    started: oneshot::Sender<std::result::Result<(), String>>,
) {
    let state = Arc::clone(state);

    tokio::spawn(async move {
        let _work = state.track_work();
        let (_slot, gate) = hold_pass_slot(&state).await;

        if let Some(error) = state.reload_error().await {
            let _ = started.send(Err(crate::reload_error_message(&error)));
            return;
        }

        let committed_path = state.config_snapshot().await.state.config_path.clone();
        if let Some(request_path) = &request.config_path
            && request_path != &committed_path
        {
            let _ = started.send(Err(format!(
                "config_path mismatch: daemon {}, request {}",
                committed_path.display(),
                request_path.display()
            )));
            return;
        }

        let signal = Arc::new(StartSignal::new(started));
        let consumer = Arc::new(PassConsumer::control(events));
        let result = run_locked_pass(
            &state,
            UpdateScope::All,
            ForceMode::from(request.force),
            request.jobs,
            consumer,
            Some(Arc::clone(&signal)),
        )
        .await;
        match result {
            Ok(outcome) => state.broadcast_update(&outcome).await,
            Err(error) => log::debug!("Control update did not start: {error:#}"),
        }
        drop(gate);
    });
}

/// Validates one pass on a copy of the Logic index and returns the prepared
/// index with every Entity failure reason.
///
/// A refused Entity never reaches the index, so the caller must report it and
/// make the next pass compile it again. A path conflict fails the whole pass
/// and keeps the previous index: the work runs on a clone and the caller swaps
/// it in only after it accepts the prepared index.
pub(crate) fn prepare_ingest(
    logic: &LogicEngine,
    actor: &LuaActor,
    outcome: &PassOutcome,
    parsed: impl Iterator<Item = ParsedEntity>,
) -> Result<PreparedIngest> {
    let mut next = logic.clone();
    let mut per_type = PerTypeUpdates::new();
    let mut failures = Vec::new();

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
        let (indexed, logic_error) = index_update_entity(&mut next, actor, parsed);

        if let Some(error) = indexed.error {
            if error
                .downcast_ref::<datamile_logic::PathConflict>()
                .is_some()
            {
                return Err(error);
            }
            let error_text = match logic_error {
                Some(logic_error) => format!("{logic_error}; {error}"),
                None => error.to_string(),
            };
            failures.push(EntityFailure {
                key: indexed.key,
                error: error_text,
                state_entry: StateEntryAction::Drop,
            });
            continue;
        }

        if let Some(error) = logic_error {
            failures.push(EntityFailure {
                key: indexed.key.clone(),
                error,
                state_entry: StateEntryAction::Keep,
            });
        }

        // The index always takes the fresh data; only a changed lock is worth
        // telling clients about.
        if !outcome.changed.contains(&indexed.key) {
            continue;
        }

        let entry = per_type.entry(indexed.media_type).or_default();
        entry.changed.push(indexed.id);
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

    Ok(PreparedIngest {
        next,
        result: IngestResult {
            per_type,
            failures,
            logic_changed,
            removed: 0,
            state_failed: 0,
        },
    })
}

/// Drops the state entries of refused Entities. This runs on a blocking
/// thread because it reads and writes state files.
fn drop_failed_state_entries(state: &ServerState, failures: &mut [EntityFailure]) {
    let mut to_drop: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for failure in failures
        .iter()
        .filter(|failure| failure.state_entry == StateEntryAction::Drop)
    {
        to_drop
            .entry(failure.key.media_type.clone())
            .or_default()
            .push(failure.key.dir.clone());
    }

    let mut drop_errors: BTreeMap<String, String> = BTreeMap::new();
    for (media_type, dirs) in to_drop {
        let dirs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
        if let Err(error) = state.media.drop_state_entries(&media_type, &dirs) {
            drop_errors.insert(media_type, error.to_string());
        }
    }

    for failure in failures
        .iter_mut()
        .filter(|failure| failure.state_entry == StateEntryAction::Drop)
    {
        if let Some(error) = drop_errors.get(&failure.key.media_type) {
            failure.error =
                format!("{}; its state entry is still there: {error}", failure.error);
        }
    }
}

/// Reports every Entity that failed its Logic evaluation or index upsert.
fn report_failures(
    failures: &[EntityFailure],
    consumer: &PassConsumer,
    result: &mut PassResult,
) {
    for failure in failures {
        consumer.event(&UpdateEvent::Failed {
            media_type: failure.key.media_type.clone(),
            dir: Some(failure.key.dir.clone()),
            error: failure.error.clone(),
        });
        result.failed += 1;
    }
}
