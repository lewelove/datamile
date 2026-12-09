//! The update pass: the wire type, the sinks, the result types, the composition,
//! the local path and the state-file load.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use datamile_lock::EntityKey;
use serde::{Deserialize, Serialize};

use crate::compiler::CompiledRoot;
use crate::deps::MediaShared;
use crate::schema::Discovery;
use crate::stat::{RootStates, load_state};
use crate::state::{MediaState, state_path};

mod compile;
mod plan;
mod record;

#[cfg(test)]
mod tests;

use compile::{Compiled, Outcome, compile_roots, outcome_of};
use plan::{Planned, plan_work};
use record::{Recorded, record_state};

pub use crate::deps::UpdateScope;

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
pub struct PassOutcome {
    pub result: PassResult,
    pub(crate) compiled: Vec<CompiledRoot>,
    /// Entities whose lock bytes changed or that are new. Only these are
    /// broadcast, so a re-verified root stays quiet for clients.
    pub changed: BTreeSet<EntityKey>,
    pub removed: Vec<EntityKey>,
    /// Root entities that had a state entry before this pass, which is what
    /// tells an added entity from an updated one.
    pub(crate) known: HashSet<EntityKey>,
}

/// How one pass classified a compiled root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootChange {
    Added,
    Updated,
    Unchanged,
}

impl PassOutcome {
    /// The keys of every root this pass compiled, in compile order.
    pub fn compiled_keys(&self) -> impl Iterator<Item = EntityKey> + '_ {
        self.compiled.iter().map(CompiledRoot::key)
    }

    /// How this pass classified one compiled entity.
    ///
    /// A key the index already knew is updated only when its lock bytes
    /// changed, so a re-verified root stays unchanged.
    #[must_use]
    pub fn classification(&self, key: &EntityKey) -> RootChange {
        if !self.known.contains(key) {
            RootChange::Added
        } else if self.changed.contains(key) {
            RootChange::Updated
        } else {
            RootChange::Unchanged
        }
    }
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
    crate::config::validate_jobs(jobs).map_err(anyhow::Error::msg)?;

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
