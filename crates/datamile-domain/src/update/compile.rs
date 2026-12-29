//! The compile pool and its ordered results.

use std::sync::atomic::{AtomicUsize, Ordering};

use datamile_fs::SelfWrites;

use crate::compiler::{CompiledRoot, compile_root};
use crate::lua_vm::MediaVm;
use crate::schema::DiscoveredRoot;
use crate::state::{MediaState, open_engine};
use crate::worker_pool;

/// One dirty root's compile result. The results keep discovery order.
pub(super) enum CompiledRootOutcome {
    Compiled(Box<CompiledRoot>),
    Failed {
        entity: DiscoveredRoot,
        error: String,
    },
}

/// Compiles every dirty root and returns one outcome per input in input order.
///
/// The pool starts one worker per thread and each worker opens its VM on its
/// first root. An error that prevents the pool from starting fails every root
/// with that error, so the pass counts them instead of calling the pass clean.
pub(super) fn compile_roots(
    state: &MediaState,
    dirty: &[DiscoveredRoot],
    jobs: Option<usize>,
    active_writes: &SelfWrites,
) -> Vec<CompiledRootOutcome> {
    // A pass with nothing to compile is the common case: a watcher event that
    // changed nothing. Do not build a pool for it.
    if dirty.is_empty() {
        return Vec::new();
    }

    let threads = worker_pool::thread_count(jobs, dirty.len());
    let next = AtomicUsize::new(0);

    // Opening one VM per entity runs the whole config once per entity, which
    // costs more than most entities take to compile. One VM per worker pays
    // that cost once, and the shared cursor keeps fast entities from queueing
    // behind a slow one.
    let per_thread = worker_pool::run_on_each_thread(threads, || {
        compile_worker(state, dirty, &next, active_writes)
    });

    let per_thread = match per_thread {
        Ok(per_thread) => per_thread,
        Err(error) => {
            let error = format!("{error:#}");
            return dirty
                .iter()
                .cloned()
                .map(|entity| CompiledRootOutcome::Failed {
                    entity,
                    error: error.clone(),
                })
                .collect();
        }
    };

    let mut outcomes: Vec<Option<CompiledRootOutcome>> =
        dirty.iter().map(|_| None).collect();
    for (index, result) in per_thread.into_iter().flatten() {
        let outcome = match result {
            Ok(root) => CompiledRootOutcome::Compiled(Box::new(root)),
            Err(error) => CompiledRootOutcome::Failed {
                entity: dirty[index].clone(),
                error,
            },
        };
        outcomes[index] = Some(outcome);
    }

    outcomes
        .into_iter()
        .map(|outcome| outcome.expect("every dirty root has one compile outcome"))
        .collect()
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
) -> Vec<(usize, Result<CompiledRoot, String>)> {
    let mut engine: Option<MediaVm> = None;
    let mut compiled = Vec::new();

    loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(entity) = entities.get(index) else {
            break;
        };
        let vm = match engine.take() {
            Some(vm) => vm,
            None => match open_engine(state) {
                Ok(vm) => vm,
                Err(error) => {
                    compiled.push((
                        index,
                        Err(format!("failed to open a compile VM: {error}")),
                    ));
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
                compiled.push((index, Ok(compiled_root)));
            }
            // The VM is dropped here, not put back: a failed compile may have
            // left it half-built.
            Err(error) => {
                compiled.push((index, Err(error.to_string())));
            }
        }
    }

    compiled
}
