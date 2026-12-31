//! The update pass: its event type, its callback seam, the pass entry, the
//! shared log and JSON line functions, the local path, and the state-file load.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_lock::{EntityKey, LockFile};
use serde::{Deserialize, Serialize};

use crate::compiler::CompiledRoot;
use crate::deps::MediaShared;
use crate::schema::{DiscoveredRoot, Discovery};
use crate::stat::{RootStates, load_state};
use crate::state::{MediaState, state_path};

mod compile;
mod plan;
mod record;

#[cfg(test)]
mod tests;

use compile::{CompiledRootOutcome, compile_roots};
use plan::{Planned, RootWork, ScopedRoot, plan_work};
pub use record::StateCommit;
pub(crate) use record::record_state;

pub use crate::deps::UpdateScope;

/// Media type word used by a failure that stops a started pass.
const WHOLE_PASS_FAILURE_MEDIA_TYPE: &str = "-";

/// One typed line of a pass. Rendered through `Display` for logs and encoded
/// by `encode_line` for a control connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum UpdateEvent {
    Started {
        discovered: usize,
        dirty: usize,
    },
    Added {
        media_type: String,
        id: String,
        dir: PathBuf,
    },
    Updated {
        media_type: String,
        id: String,
        dir: PathBuf,
    },
    Unchanged {
        media_type: String,
        id: String,
        dir: PathBuf,
    },
    Removed {
        media_type: String,
        dir: PathBuf,
    },
    Failed {
        media_type: String,
        dir: Option<PathBuf>,
        error: String,
    },
    Finished {
        discovered: usize,
        added: usize,
        updated: usize,
        unchanged: usize,
        removed: usize,
        failed: usize,
    },
}

impl std::fmt::Display for UpdateEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Started { discovered, dirty } => {
                write!(f, "Verifying {discovered} roots ({dirty} dirty)...")
            }
            Self::Added {
                media_type,
                id,
                dir,
            } => write!(f, "Added {media_type} '{id}' ({})", dir.display()),
            Self::Updated {
                media_type,
                id,
                dir,
            } => write!(f, "Updated {media_type} '{id}' ({})", dir.display()),
            Self::Unchanged {
                media_type,
                id,
                dir,
            } => write!(f, "Unchanged {media_type} '{id}' ({})", dir.display()),
            Self::Removed { media_type, dir } => {
                write!(f, "Removed {media_type} ({})", dir.display())
            }
            Self::Failed {
                media_type,
                dir: Some(dir),
                error,
            } => write!(f, "Failed {media_type} ({}): {error}", dir.display()),
            Self::Failed {
                media_type,
                dir: None,
                error,
            } => write!(f, "Failed {media_type}: {error}"),
            Self::Finished {
                discovered,
                added,
                updated,
                unchanged,
                removed,
                failed,
            } => write!(
                f,
                "Finished: {discovered} discovered, {added} added, {updated} updated, \
                 {unchanged} unchanged, {removed} removed, {failed} failed."
            ),
        }
    }
}

/// Writes one event to the process logger at its own level.
pub fn log_event(event: &UpdateEvent) {
    match event {
        UpdateEvent::Failed { .. } => log::error!("{event}"),
        UpdateEvent::Unchanged { .. } => log::debug!("{event}"),
        _ => log::info!("{event}"),
    }
}

/// Encodes one event as one JSON line without a trailing newline.
#[must_use]
pub fn encode_line(event: &UpdateEvent) -> String {
    serde_json::to_string(event).expect("an UpdateEvent always serializes")
}

/// Whether a pass must recompile everything or only dirty roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForceMode {
    Force,
    Preserve,
}

impl From<bool> for ForceMode {
    fn from(force: bool) -> Self {
        if force { Self::Force } else { Self::Preserve }
    }
}

/// Counts per outcome. The command's exit status comes from `failed`, never from
/// counting received lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassResult {
    pub discovered: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub failed: usize,
}

impl PassResult {
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.failed == 0
    }
}

/// What one pass produced: the counts, the roots it compiled and the keys that
/// changed or left the index.
///
/// The pass touches no entity index and no client payload. The caller ingests
/// [`crate::ParsedEntity`] records and decides what to broadcast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassCompletion {
    /// The pass produced its normal outcome.
    Complete,
    /// A failure stopped the pass after it emitted `Started`. The caller
    /// emits `Finished` for the counts and ingests nothing.
    Aborted,
}

pub struct PassOutcome {
    pub result: PassResult,
    pub completion: PassCompletion,
    pub(crate) compiled: Vec<CompiledRoot>,
    /// Entities whose lock bytes changed or that are new. Only these are
    /// broadcast, so a re-verified root stays quiet for clients.
    pub changed: BTreeSet<EntityKey>,
    pub removed: Vec<EntityKey>,
}

/// What a compiled root became against the entries known before the pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Added,
    Updated,
    Unchanged,
}

fn outcome_of(compiled: &CompiledRoot, known: &HashSet<EntityKey>) -> Outcome {
    if !known.contains(&compiled.key()) {
        Outcome::Added
    } else if compiled.modified {
        Outcome::Updated
    } else {
        Outcome::Unchanged
    }
}

fn root_outcome_event(compiled: &CompiledRoot, outcome: Outcome) -> UpdateEvent {
    let media_type = compiled.media_type().to_string();
    let id = compiled.id().to_string();
    let dir = compiled.dir.clone();

    match outcome {
        Outcome::Added => UpdateEvent::Added {
            media_type,
            id,
            dir,
        },
        Outcome::Updated => UpdateEvent::Updated {
            media_type,
            id,
            dir,
        },
        Outcome::Unchanged => UpdateEvent::Unchanged {
            media_type,
            id,
            dir,
        },
    }
}

/// Builds the `Unchanged` event for a clean root from its stored lock.
fn clean_root_event(root: &DiscoveredRoot) -> std::result::Result<UpdateEvent, String> {
    let lock = LockFile::read(&root.dir, &root.media_type).map_err(|e| e.to_string())?;

    Ok(UpdateEvent::Unchanged {
        media_type: root.media_type.clone(),
        id: lock.entity.id,
        dir: root.dir.clone(),
    })
}

/// One media root's state, loaded before anything is compiled.
struct MediaRootPlan {
    media_type: String,
    states: RootStates,
}

/// One media root failure found while the pass prepared its worklist.
struct LoadFailure {
    media_type: String,
    error: String,
}

/// What the load step produced: the plans it could build and the media roots it
/// failed to load.
struct Loaded {
    plans: Vec<MediaRootPlan>,
    failures: Vec<LoadFailure>,
}

/// Loads every media root's state file and returns the failures in [`Loaded`].
///
/// A media root that fails on its own is reported after `Started` and skipped;
/// the rest of the pass continues.
fn load_plans(state: &MediaState, discovery: &Discovery) -> Loaded {
    let mut failures = Vec::new();
    let mut broken: HashSet<String> = HashSet::new();

    for (media_type, error) in &discovery.failures {
        failures.push(LoadFailure {
            media_type: media_type.clone(),
            error: error.to_string(),
        });
        broken.insert(media_type.clone());
    }

    let mut plans = Vec::new();
    for (media_type, init) in state.media_roots() {
        if broken.contains(&media_type) {
            continue;
        }

        let path = state_path(&state.cache_root, &state.config_path, &media_type, &init);

        match load_state(&path) {
            Ok(states) => plans.push(MediaRootPlan { media_type, states }),
            Err(error) => failures.push(LoadFailure {
                media_type,
                error: error.to_string(),
            }),
        }
    }

    Loaded { plans, failures }
}

/// Builds the event that closes every Update event stream.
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

/// Emits the line that closes the stream and gives the CLI its exit status.
///
/// The pass itself does not emit it: only the caller knows whether ingest is
/// part of the update, and the counts must include what ingest refused.
pub fn emit_finished(on_event: &dyn Fn(&UpdateEvent), result: &PassResult) {
    on_event(&finished_event(result));
}

/// Builds the one `Failed` event for a failure that stops a started pass.
fn whole_pass_failure_event(error: &str) -> UpdateEvent {
    UpdateEvent::Failed {
        media_type: WHOLE_PASS_FAILURE_MEDIA_TYPE.to_string(),
        dir: None,
        error: error.to_string(),
    }
}

/// Emits one whole-pass failure event and counts it in `result`.
pub fn emit_whole_pass_failure(
    on_event: &dyn Fn(&UpdateEvent),
    result: &mut PassResult,
    error: &str,
) {
    on_event(&whole_pass_failure_event(error));
    result.failed += 1;
}

/// The state the shared slot holds, or an error when nothing loaded it yet.
fn loaded_state(shared: &Arc<MediaShared>) -> Result<MediaState> {
    shared.state().context("Media state is not loaded")
}

/// One compile and state update pass over an already discovered root set.
///
/// The pass emits `Started`, the root outcomes in discovery order, the removed
/// events, and any per-Entity failures. The caller emits `Finished` after any
/// Entity index ingest work.
///
/// A failure that stops the pass after `Started` emits one `Failed` event with
/// media type `"-"` and no dir, then returns an aborted outcome so the caller
/// can close the stream with `Finished`.
pub fn run_update(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    discovery: &Discovery,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    on_event: &dyn Fn(&UpdateEvent),
) -> Result<PassOutcome> {
    let mut outcome =
        compile_update(shared, state, discovery, scope, force, jobs, on_event)?;
    let committed = match record_state(
        shared,
        state,
        &outcome.compiled,
        &outcome.removed,
        on_event,
    ) {
        Ok(committed) => committed,
        Err(error) => return Ok(aborted_outcome(outcome.result, &error, on_event)),
    };
    outcome.result.removed += committed.removed;
    outcome.result.failed += committed.failed;

    Ok(outcome)
}

/// Compiles the pass and returns the records the caller must ingest before
/// the state commit writes their state entries.
///
/// A caller that owns an Entity index runs this first, ingests and validates
/// the records, then records the pass state. A pass that fails ingest writes
/// no state entry, so the next preserving pass compiles the root again.
pub fn compile_update(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    discovery: &Discovery,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    on_event: &dyn Fn(&UpdateEvent),
) -> Result<PassOutcome> {
    let Loaded { plans, failures } = load_plans(state, discovery);
    let Planned {
        scoped_roots,
        dirty,
        removals,
        known,
    } = plan_work(&plans, &discovery.roots, scope, force)?;

    // A removal scope does its affected-root work without reporting roots in
    // its start counts.
    let removal = matches!(scope, UpdateScope::Removal { .. });
    let discovered = if removal { 0 } else { scoped_roots.len() };
    let dirty_reported = if removal { 0 } else { dirty.len() };
    let mut result = PassResult {
        discovered,
        ..PassResult::default()
    };
    on_event(&UpdateEvent::Started {
        discovered,
        dirty: dirty_reported,
    });

    for failure in failures {
        on_event(&UpdateEvent::Failed {
            media_type: failure.media_type,
            dir: None,
            error: failure.error,
        });
        result.failed += 1;
    }

    // The watcher drains this set while the update pass runs, so a lock write
    // must land here as it happens. A pass-local set reaches the watcher only
    // after the last compile, and every event fired meanwhile queues a second
    // update pass.
    let jobs = jobs.or(state.compiler_jobs);
    let mut compile_outcomes =
        compile_roots(state, &dirty, jobs, &shared.active_writes).into_iter();

    let mut compiled_roots = Vec::new();
    let mut changed = BTreeSet::new();

    // `plan_work` builds `dirty` from the compile entries of `scoped_roots`
    // in this same discovery order, so each compile entry consumes one outcome.
    for ScopedRoot { root, work } in scoped_roots {
        match work {
            RootWork::Compile => {
                let outcome = compile_outcomes
                    .next()
                    .expect("every dirty root has one compile outcome");
                if let Some(compiled) = emit_compile_outcome(
                    outcome,
                    &known,
                    &mut result,
                    &mut changed,
                    on_event,
                ) {
                    compiled_roots.push(compiled);
                }
            }
            RootWork::ReportClean => {
                emit_clean_outcome(&root, &mut result, on_event);
            }
        }
    }
    debug_assert!(compile_outcomes.next().is_none());

    Ok(PassOutcome {
        result,
        completion: PassCompletion::Complete,
        compiled: compiled_roots,
        changed,
        removed: removals,
    })
}

/// Emits one compile outcome and returns the compiled root on success.
fn emit_compile_outcome(
    outcome: CompiledRootOutcome,
    known: &HashSet<EntityKey>,
    result: &mut PassResult,
    changed: &mut BTreeSet<EntityKey>,
    on_event: &dyn Fn(&UpdateEvent),
) -> Option<CompiledRoot> {
    match outcome {
        CompiledRootOutcome::Compiled(compiled) => Some(record_compiled_root(
            *compiled, known, result, changed, on_event,
        )),
        CompiledRootOutcome::Failed { entity, error } => {
            on_event(&UpdateEvent::Failed {
                media_type: entity.media_type,
                dir: Some(entity.dir),
                error,
            });
            result.failed += 1;
            None
        }
    }
}

/// Emits one compiled root event and returns the root for state recording.
fn record_compiled_root(
    compiled: CompiledRoot,
    known: &HashSet<EntityKey>,
    result: &mut PassResult,
    changed: &mut BTreeSet<EntityKey>,
    on_event: &dyn Fn(&UpdateEvent),
) -> CompiledRoot {
    let outcome = outcome_of(&compiled, known);
    on_event(&root_outcome_event(&compiled, outcome));
    match outcome {
        Outcome::Added => result.added += 1,
        Outcome::Updated => result.updated += 1,
        Outcome::Unchanged => result.unchanged += 1,
    }
    if outcome != Outcome::Unchanged {
        changed.insert(compiled.key());
    }
    compiled
}

/// Emits the clean outcome for a root that did not compile.
fn emit_clean_outcome(
    root: &DiscoveredRoot,
    result: &mut PassResult,
    on_event: &dyn Fn(&UpdateEvent),
) {
    match clean_root_event(root) {
        Ok(event) => {
            on_event(&event);
            result.unchanged += 1;
        }
        Err(error) => {
            on_event(&UpdateEvent::Failed {
                media_type: root.media_type.clone(),
                dir: Some(root.dir.clone()),
                error,
            });
            result.failed += 1;
        }
    }
}

/// Closes a started pass that hit a fatal error with one whole-pass `Failed`
/// event and an outcome the caller can finish.
fn aborted_outcome(
    mut result: PassResult,
    error: &anyhow::Error,
    on_event: &dyn Fn(&UpdateEvent),
) -> PassOutcome {
    emit_whole_pass_failure(on_event, &mut result, &format!("{error:#}"));

    PassOutcome {
        result,
        completion: PassCompletion::Aborted,
        compiled: Vec::new(),
        changed: BTreeSet::new(),
        removed: Vec::new(),
    }
}

/// Runs one pass in this process, for a CLI that holds the instance lock.
///
/// The config was loaded moments ago, and a load rejects any discovery failure,
/// so the roots it found are the whole picture. Reusing them means `init.lua`
/// runs once and the library is walked once.
pub fn run_local(
    shared: &Arc<MediaShared>,
    force: ForceMode,
    jobs: Option<i64>,
    on_event: &dyn Fn(&UpdateEvent),
) -> Result<PassResult> {
    let jobs = crate::config::validate_jobs(jobs).map_err(anyhow::Error::msg)?;

    let state = loaded_state(shared)?;
    let discovery = Discovery {
        roots: state.roots.clone(),
        failures: Vec::new(),
    };

    let outcome = run_update(
        shared,
        &state,
        &discovery,
        &UpdateScope::All,
        force,
        jobs,
        on_event,
    )?;
    emit_finished(on_event, &outcome.result);
    Ok(outcome.result)
}

/// A path that no longer exists keeps its raw form, so a vanished target still
/// compares against the state entry it must remove.
pub(crate) fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
