//! Batch logic evaluation for a full index pass.
//!
//! `evaluate_in_parallel` evaluates a set of stored locks on a worker pool sized
//! for the pass. Each worker opens one VM, so the configuration loads once per
//! worker instead of once per entity. The caller decides when a pass is worth a
//! pool at all.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use datamile_logic::{BytecodeChunk, EvaluatedEntity};

use crate::load::load_config_only;
use crate::lua_vm::MediaVm;
use crate::worker_pool::{self, PoolCost};

/// One stored entity to evaluate: its media type and its read chunk handles.
#[derive(Clone, Debug)]
pub struct EvaluationRequest {
    pub media_type: Arc<str>,
    pub read_chunks: Arc<BTreeMap<String, BytecodeChunk>>,
}

/// Evaluates one batch on one already-open VM, in request order.
#[must_use]
pub fn evaluate_on_vm(
    vm: &MediaVm,
    requests: &[EvaluationRequest],
) -> Vec<Result<EvaluatedEntity>> {
    requests
        .iter()
        .map(|request| {
            vm.evaluate_logic_chunks(&request.media_type, &request.read_chunks)
        })
        .collect()
}

/// Evaluates a batch on `threads` workers, each with its own VM from `open`.
///
/// Results come back in request order. A worker that cannot open its VM fails
/// the whole pass, because a pass that evaluated part of the index on a missing
/// configuration must not look like a success. A failed lock or a throwing hook
/// fails that entity alone, and the worker keeps its VM: a logic hook runs on a
/// fresh entity table, so a failed hook leaves nothing to reset.
///
/// `open` is a parameter, not a fixed call, so a test can count the VMs a pass
/// opens without touching the filesystem.
pub fn evaluate_in_parallel<F>(
    open: F,
    requests: &[EvaluationRequest],
    threads: usize,
    cost: &PoolCost,
) -> Result<Vec<Result<EvaluatedEntity>>>
where
    F: Fn() -> Result<MediaVm> + Sync,
{
    if requests.is_empty() {
        return Ok(Vec::new());
    }

    let next = AtomicUsize::new(0);
    let per_thread = worker_pool::run_on_each_thread(threads, || {
        evaluate_worker(&open, requests, &next, cost)
    })?;

    let mut ordered: Vec<(usize, Result<EvaluatedEntity>)> =
        Vec::with_capacity(requests.len());
    for worker in per_thread {
        ordered.extend(worker?);
    }

    // A shared cursor finishes out of order, so each worker reports the index it
    // took.
    ordered.sort_unstable_by_key(|(index, _)| *index);

    Ok(ordered.into_iter().map(|(_, result)| result).collect())
}

/// Opens a config-only VM for a pass that evaluates logic.
///
/// A pass that cannot open its VM must not look like a success, so the error
/// names the file it could not read.
pub fn open_logic_vm(config_path: &Path) -> Result<MediaVm> {
    Ok(load_config_only(config_path)
        .context("failed to open a logic VM")?
        .vm)
}

/// Evaluates every item one worker claims, on one lazily opened VM.
fn evaluate_worker<F>(
    open: &F,
    requests: &[EvaluationRequest],
    next: &AtomicUsize,
    cost: &PoolCost,
) -> Result<Vec<(usize, Result<EvaluatedEntity>)>>
where
    F: Fn() -> Result<MediaVm> + Sync,
{
    let mut results = Vec::new();
    let mut engine: Option<MediaVm> = None;

    while let Some(index) = claim(next, requests.len()) {
        let vm = if let Some(vm) = engine.take() {
            vm
        } else {
            let started = Instant::now();
            let vm = open()?;
            cost.record_boot(started.elapsed());
            vm
        };

        let request = &requests[index];
        let result = vm.evaluate_logic_chunks(&request.media_type, &request.read_chunks);
        engine = Some(vm);
        results.push((index, result));
    }

    Ok(results)
}

/// Takes the next unclaimed index, or `None` when the work is gone.
fn claim(next: &AtomicUsize, len: usize) -> Option<usize> {
    let index = next.fetch_add(1, Ordering::Relaxed);

    (index < len).then_some(index)
}
