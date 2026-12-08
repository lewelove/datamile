//! Batch logic evaluation for a full index pass.
//!
//! `evaluate_batch` evaluates a set of stored locks on a Rayon pool. Each worker
//! opens one config-only VM, so the configuration loads once per worker instead
//! of once per entity. The server decides when a pass is large enough to use
//! this path.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_logic::EvaluatedEntity;
use rayon::prelude::*;

use crate::load::load_config_only;
use crate::lua_vm::MediaVm;

/// One stored entity to evaluate: its media type and its lock JSON.
#[derive(Clone, Debug)]
pub struct EvaluationRequest {
    pub media_type: Arc<str>,
    pub raw_json: Arc<str>,
}

/// How many logic workers a pass may use.
///
/// `jobs` comes from `compiler.jobs`. `None` means the available parallelism.
/// The result is never zero.
#[must_use]
pub fn worker_count(jobs: Option<usize>) -> usize {
    let default_jobs =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    jobs.unwrap_or(default_jobs).max(1)
}

/// Evaluates every request and returns one result per request, in the same
/// order.
///
/// Each worker opens one config-only VM. A worker that cannot open its VM fails
/// the whole batch, because a pass that evaluates part of the index on a
/// missing configuration must not look like a success.
pub fn evaluate_batch(
    config_path: &Path,
    requests: &[EvaluationRequest],
    jobs: Option<usize>,
) -> Result<Vec<Result<EvaluatedEntity>>> {
    if requests.is_empty() {
        return Ok(Vec::new());
    }

    let threads = worker_count(jobs).min(requests.len());
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .context("failed to build the logic pool")?;

    // One contiguous chunk per worker keeps the results in request order.
    let chunk_size = requests.len().div_ceil(threads);
    let chunks: Vec<Result<Vec<Result<EvaluatedEntity>>>> = pool.install(|| {
        requests
            .par_chunks(chunk_size)
            .map(|chunk| evaluate_chunk(config_path, chunk))
            .collect()
    });

    let mut results = Vec::with_capacity(requests.len());
    for chunk in chunks {
        results.extend(chunk?);
    }

    Ok(results)
}

/// Evaluates one batch on one already-open VM, in request order.
#[must_use]
pub fn evaluate_on_vm(
    vm: &MediaVm,
    requests: &[EvaluationRequest],
) -> Vec<Result<EvaluatedEntity>> {
    requests
        .iter()
        .map(|request| vm.evaluate_logic_json(&request.media_type, &request.raw_json))
        .collect()
}

/// Evaluates one worker's share on one config-only VM.
fn evaluate_chunk(
    config_path: &Path,
    requests: &[EvaluationRequest],
) -> Result<Vec<Result<EvaluatedEntity>>> {
    let vm = load_config_only(config_path)
        .context("failed to open a logic VM")?
        .vm;

    Ok(evaluate_on_vm(&vm, requests))
}
