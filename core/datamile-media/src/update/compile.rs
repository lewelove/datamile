//! The compile pool, its worker loop and the added, updated or unchanged
//! decision.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use datamile_fs::SelfWrites;
use datamile_lua_domain::DomainLuaEngine;

use super::{UpdateEvent, UpdateSink};
use crate::compiler::{CompiledRoot, compile_root};
use crate::schema::DiscoveredRoot;
use crate::state::{MediaState, open_engine};

/// What the compile step produced: the roots it compiled and how many it
/// failed to compile.
pub(super) struct Compiled {
    pub roots: Vec<CompiledRoot>,
    pub failures: usize,
}

/// What a compiled entity became, against the entries known before the pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Added,
    Updated,
    Unchanged,
}

/// The one decision behind both the event and the counter, so the two cannot
/// disagree.
pub(super) fn outcome_of(
    compiled: &CompiledRoot,
    known: &HashSet<(String, PathBuf)>,
) -> Outcome {
    if !known.contains(&(compiled.media_type.clone(), compiled.dir.clone())) {
        Outcome::Added
    } else if compiled.modified {
        Outcome::Updated
    } else {
        Outcome::Unchanged
    }
}

fn outcome_event(
    compiled: &CompiledRoot,
    known: &HashSet<(String, PathBuf)>,
) -> UpdateEvent {
    let media_type = compiled.media_type.clone();
    let id = compiled.id.clone();
    let dir = compiled.dir.clone();

    match outcome_of(compiled, known) {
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

pub(super) fn compile_roots(
    state: &MediaState,
    dirty: &[DiscoveredRoot],
    jobs: Option<usize>,
    active_writes: &SelfWrites,
    known: &HashSet<(String, PathBuf)>,
    sink: &dyn UpdateSink,
) -> Compiled {
    // A pass with nothing to compile is the common case: a watcher event that
    // changed nothing. Do not build a pool for it.
    if dirty.is_empty() {
        return Compiled {
            roots: Vec::new(),
            failures: 0,
        };
    }

    let default_jobs =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let threads = jobs.unwrap_or(default_jobs).max(1).min(dirty.len());
    let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(threads).build() else {
        let failed = dirty.len();
        for entity in dirty {
            sink.event(&UpdateEvent::Failed {
                media_type: entity.media_type.clone(),
                dir: Some(entity.dir.clone()),
                error: "failed to build the compile pool".to_string(),
            });
        }
        return Compiled {
            roots: Vec::new(),
            failures: failed,
        };
    };

    let failures = Mutex::new(0usize);
    let next = AtomicUsize::new(0);

    // Opening one VM per entity runs the whole config once per entity, which
    // costs more than most entities take to compile. One VM per worker pays
    // that cost once, and the shared cursor keeps fast entities from queueing
    // behind a slow one.
    let compiled: Vec<CompiledRoot> = pool
        .broadcast(|_| {
            compile_worker(state, dirty, &next, active_writes, known, sink, &failures)
        })
        .into_iter()
        .flatten()
        .collect();

    let failures = failures
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    Compiled {
        roots: compiled,
        failures,
    }
}

/// Compiles entities off the shared cursor until it runs dry, on one VM.
///
/// The VM never leaves this worker's stack: it is opened on the first entity
/// it takes and dropped after a failed compile, so the next entity starts on a
/// fresh config.
fn compile_worker(
    state: &MediaState,
    entities: &[DiscoveredRoot],
    next: &AtomicUsize,
    active_writes: &SelfWrites,
    known: &HashSet<(String, PathBuf)>,
    sink: &dyn UpdateSink,
    failures: &Mutex<usize>,
) -> Vec<CompiledRoot> {
    let mut engine: Option<DomainLuaEngine> = None;
    let mut compiled = Vec::new();

    while let Some(entity) = entities.get(next.fetch_add(1, Ordering::Relaxed)) {
        let vm = match engine.take() {
            Some(vm) => vm,
            None => match open_engine(state) {
                Ok(vm) => vm,
                Err(e) => {
                    report_failure(
                        sink,
                        failures,
                        entity,
                        format!("failed to open a compile VM: {e}"),
                    );
                    continue;
                }
            },
        };

        match compile_root(
            &vm,
            &entity.media_type,
            &entity.dir,
            &state.cache_root,
            Some(active_writes),
        ) {
            Ok(compiled_root) => {
                engine = Some(vm);
                sink.event(&outcome_event(&compiled_root, known));
                compiled.push(compiled_root);
            }
            // The VM is dropped here, not put back: a failed compile may have
            // left it half-built.
            Err(error) => report_failure(sink, failures, entity, error.to_string()),
        }
    }

    compiled
}

/// Reports a failed entity on the pass sink and counts it.
fn report_failure(
    sink: &dyn UpdateSink,
    failures: &Mutex<usize>,
    entity: &DiscoveredRoot,
    error: String,
) {
    sink.event(&UpdateEvent::Failed {
        media_type: entity.media_type.clone(),
        dir: Some(entity.dir.clone()),
        error,
    });
    if let Ok(mut count) = failures.lock() {
        *count += 1;
    }
}
