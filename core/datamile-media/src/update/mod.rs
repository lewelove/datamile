//! The update pass: the wire type, the sinks, the result types, the composition,
//! the local path and the state-file load.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use datamile_lock::EntityKey;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::compiler::CompiledRoot;
use crate::deps::MediaShared;
use crate::schema::{Discovery, discover_roots};
use crate::stat::{RootStates, load_state};
use crate::state::{MediaState, open_engine, state_path};

mod compile;
mod daemon;
mod plan;
mod record;

#[cfg(test)]
mod tests;

use compile::{Compiled, Outcome, compile_roots, outcome_of};
pub(crate) use daemon::{run_scope_update, scope_for_request};
use plan::{Planned, plan_work};
use record::{Recorded, record_state};

pub use crate::deps::UpdateScope;

/// One update request, as the HTTP API and the CLI send it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateRequest {
    pub path: Option<String>,
    #[serde(default)]
    pub media_type: Option<String>,
    /// Exact entity keys to recompile. Non-empty means `path` and `media_type`
    /// are ignored, so forcing one entity never recompiles its sibling media
    /// types in the same directory.
    #[serde(default)]
    pub entities: Vec<EntityKey>,
    #[serde(default)]
    pub force: bool,
    pub jobs: Option<usize>,
}

impl UpdateRequest {
    /// A pass that keeps existing state instead of forcing a recompile.
    #[must_use]
    pub fn preserve() -> Self {
        Self::default()
    }
}

/// What one caller must broadcast after a pass. The media engine never sends
/// WebSocket payloads itself.
#[derive(Debug, Clone, Default)]
pub struct UpdateOutcome {
    pub result: PassResult,
    pub updates: Vec<MediaUpdate>,
}

/// One media type's changed entities, ready for the `MEDIA_UPDATED` payload.
#[derive(Debug, Clone)]
pub struct MediaUpdate {
    pub media_type: String,
    pub updated: HashMap<String, Box<RawValue>>,
    pub removed: Vec<String>,
    pub shelves: HashMap<String, Vec<String>>,
}

/// One typed line of a pass. Rendered through `Display` and delivered to the
/// daemon log, the CLI and the HTTP response.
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

/// Anything that receives every event of a pass.
pub trait UpdateSink: Send + Sync {
    fn event(&self, event: &UpdateEvent);
}

/// Writes every event to the logger at its own level.
pub struct LogSink;

impl UpdateSink for LogSink {
    fn event(&self, event: &UpdateEvent) {
        match event {
            UpdateEvent::Failed { .. } => log::error!("{event}"),
            UpdateEvent::Unchanged { .. } => log::debug!("{event}"),
            _ => log::info!("{event}"),
        }
    }
}

/// Forwards serialized events to one HTTP client. The queue is bounded: a
/// client that cannot keep up is unregistered and its stream ends.
pub(crate) struct StreamSink {
    tx: Mutex<Option<tokio::sync::mpsc::Sender<String>>>,
}

impl StreamSink {
    #[must_use]
    pub(crate) const fn new(tx: tokio::sync::mpsc::Sender<String>) -> Self {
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
    pub(crate) const fn new(sinks: Vec<Arc<dyn UpdateSink>>) -> Self {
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

pub(crate) struct PassOutcome {
    pub(crate) result: PassResult,
    pub(crate) compiled: Vec<CompiledRoot>,
    /// Entities whose lock bytes changed or that are new. Only these are
    /// broadcast, so a re-verified root stays quiet for clients.
    pub(crate) changed: BTreeSet<EntityKey>,
    pub(crate) removed: Vec<EntityKey>,
    /// Root entities that had a state entry before this pass, which is what
    /// tells an added entity from an updated one.
    pub(crate) known: HashSet<EntityKey>,
}

/// One media root's state, loaded before anything is compiled.
struct MediaRootPlan {
    media_type: String,
    states: RootStates,
}

/// What the load step produced: the plans it could build and the media roots it
/// failed to load.
struct Loaded {
    plans: Vec<MediaRootPlan>,
    failed: usize,
}

/// Loads every media root's state file.
///
/// A media root that fails on its own is reported without a dir and skipped; the
/// rest of the pass continues.
fn load_plans(
    state: &MediaState,
    discovery: &Discovery,
    sink: &dyn UpdateSink,
) -> Loaded {
    let mut failed = 0;
    let mut broken: HashSet<String> = HashSet::new();

    for (media_type, error) in &discovery.failures {
        sink.event(&UpdateEvent::Failed {
            media_type: media_type.clone(),
            dir: None,
            error: error.to_string(),
        });
        failed += 1;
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
            Err(error) => {
                sink.event(&UpdateEvent::Failed {
                    media_type,
                    dir: None,
                    error: error.to_string(),
                });
                failed += 1;
            }
        }
    }

    Loaded { plans, failed }
}

/// Emits the line that closes the stream and gives the CLI its exit status.
///
/// The pass itself does not emit it: only the caller knows whether ingest is
/// part of the update, and the counts must include what ingest refused.
pub(crate) fn emit_finished(sink: &dyn UpdateSink, result: &PassResult) {
    sink.event(&UpdateEvent::Finished {
        discovered: result.discovered,
        added: result.added,
        updated: result.updated,
        unchanged: result.unchanged,
        removed: result.removed,
        failed: result.failed,
    });
}

/// The state the shared slot holds, or an error when nothing loaded it yet.
fn loaded_state(shared: &Arc<MediaShared>) -> Result<MediaState> {
    shared
        .state
        .read()
        .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))?
        .clone()
        .context("Media state is not loaded")
}

/// One pass for the daemon: it rediscovers the roots, so a directory pasted into
/// the library shows up without a config reload.
pub(crate) fn run_pass(
    shared: &Arc<MediaShared>,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    sink: &dyn UpdateSink,
) -> Result<PassOutcome> {
    let state = loaded_state(shared)?;
    let engine = open_engine(&state)?;
    let discovery = discover_roots(&engine, &state.media, &state.config_dir)?;

    run_discovered(shared, &state, &discovery, scope, force, jobs, sink)
}

/// One compile and state update pass over an already discovered root set. It
/// emits `Started` first and leaves `Finished` to the caller.
///
/// The scope narrows compilation only: removals are reported whatever it says.
pub(crate) fn run_discovered(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    discovery: &Discovery,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    sink: &dyn UpdateSink,
) -> Result<PassOutcome> {
    let mut result = PassResult::default();
    let Loaded { plans, failed } = load_plans(state, discovery, sink);
    result.failed += failed;

    let Planned {
        dirty,
        removals,
        known,
        scoped,
    } = plan_work(&plans, &discovery.roots, scope, force)?;

    // A `--path` that matches no root entity would otherwise report a clean
    // pass and exit zero having done nothing. An entity key that vanished is a
    // removal, not a bad request.
    if matches!(scope, UpdateScope::Paths { .. }) && scoped == 0 && removals.is_empty() {
        bail!("no root entity matches the given path");
    }

    result.discovered = scoped;
    sink.event(&UpdateEvent::Started {
        discovered: scoped,
        dirty: dirty.len(),
    });

    // The watcher drains this set while the update pass runs, so a lock write
    // must land here as it happens. A pass-local set reaches the watcher only
    // after the last compile, and every event fired meanwhile queues a second
    // update pass.
    let jobs = jobs.or(state.compiler_jobs);
    let Compiled {
        roots: compiled,
        failures,
    } = compile_roots(state, &dirty, jobs, &shared.active_writes, &known, sink);
    result.failed += failures;

    let Recorded { removed, failed } =
        record_state(shared, state, &compiled, &removals, sink)?;
    result.removed += removed;
    result.failed += failed;

    // One decision per root: the count and the broadcast set come from the
    // same `Outcome`, so they cannot disagree.
    let mut changed = BTreeSet::new();
    for compiled in &compiled {
        let outcome = outcome_of(compiled, &known);
        if outcome != Outcome::Unchanged {
            changed.insert(compiled.key());
        }

        match outcome {
            Outcome::Added => result.added += 1,
            Outcome::Updated => result.updated += 1,
            Outcome::Unchanged => result.unchanged += 1,
        }
    }

    // Roots that were verified and found clean are `unchanged` too, so the
    // counts add up to `discovered` instead of all reading zero on a clean pass.
    result.unchanged += scoped.saturating_sub(dirty.len());

    Ok(PassOutcome {
        result,
        compiled,
        changed,
        removed: removals,
        known,
    })
}

/// Runs one pass in this process, for a CLI that holds the instance lock.
///
/// The config was loaded moments ago, and a load rejects any discovery failure,
/// so the roots it found are the whole picture. Reusing them means `init.lua`
/// runs once and the library is walked once.
pub fn run_local(
    shared: &Arc<MediaShared>,
    path: Option<PathBuf>,
    media_type: Option<&str>,
    force: ForceMode,
    jobs: Option<usize>,
    sink: &dyn UpdateSink,
) -> Result<PassResult> {
    let state = loaded_state(shared)?;
    let discovery = Discovery {
        roots: state.roots.clone(),
        failures: Vec::new(),
    };

    let media_type = media_type.map(str::to_string);
    let scope = match path {
        Some(path) => UpdateScope::Paths {
            paths: HashSet::from([path]),
            media_type,
        },
        None => UpdateScope::All { media_type },
    };

    let outcome = run_discovered(shared, &state, &discovery, &scope, force, jobs, sink)?;
    emit_finished(sink, &outcome.result);
    Ok(outcome.result)
}

/// A path that no longer exists keeps its raw form, so a vanished target still
/// compares against the state entry it must remove.
pub(crate) fn canonical_or_self(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
