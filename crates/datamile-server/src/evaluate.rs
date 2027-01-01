//! The one logic evaluation path shared by configuration reload and startup.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{
    ConfigSnapshot, EvaluationRequest, ParsedEntity, evaluate_in_parallel, open_logic_vm,
    worker_pool,
};
use datamile_logic::{EvaluatedEntity, EvaluationInput};

use crate::lua_actor::LuaActor;

/// Evaluates every request and returns one result per request, in order.
///
/// A pass whose saved serial work pays for the VM opens it costs runs on the
/// worker pool. A smaller pass, or one that cannot use more than one thread,
/// runs on the actor's warm VM. Either way a failed entity is logged and becomes
/// an empty evaluation, because one broken lock must not cost the rest of the
/// index its logic.
pub(crate) fn evaluate_requests(
    actor: &LuaActor,
    config_path: &Path,
    workers: Option<usize>,
    requests: Vec<EvaluationRequest>,
    cost: &PoolCost,
) -> Result<Vec<EvaluatedEntity>> {
    evaluate_requests_with(
        |batch| actor.evaluate_logic_batch(batch),
        config_path,
        workers,
        requests,
        cost,
    )
}

/// Evaluates every request on the supplied batch evaluator and returns one
/// result per request, in order.
pub(crate) fn evaluate_requests_with<F>(
    evaluate_batch: F,
    config_path: &Path,
    workers: Option<usize>,
    mut requests: Vec<EvaluationRequest>,
    cost: &PoolCost,
) -> Result<Vec<EvaluatedEntity>>
where
    F: Fn(Vec<EvaluationRequest>) -> Result<Vec<Result<EvaluatedEntity>>>,
{
    let count = requests.len();
    if count == 0 {
        return Ok(Vec::new());
    }

    let threads = worker_pool::thread_count(workers, count);
    let media_types: Vec<Arc<str>> = requests
        .iter()
        .map(|request| Arc::clone(&request.media_type))
        .collect();

    // The first entity is timed on the actor's warm VM. That cost, against the
    // cost of opening a worker VM, decides which path the rest of the pass
    // takes. The measurement is a real evaluation, so its result is kept.
    let rest = requests.split_off(1);

    let started = Instant::now();
    let first = evaluate_batch(requests)?;
    cost.record_per_item(started.elapsed());

    let remaining = if rest.is_empty() {
        Vec::new()
    } else if cost.pool_wins(rest.len(), threads) {
        evaluate_in_parallel(|| open_logic_vm(config_path), &rest, threads, cost)?
    } else {
        evaluate_batch(rest)?
    };

    let results: Vec<Result<EvaluatedEntity>> =
        first.into_iter().chain(remaining).collect();
    assert_eq!(results.len(), count, "one result per request");

    Ok(results
        .into_iter()
        .enumerate()
        .map(|(index, result)| match result {
            Ok(evaluation) => evaluation,
            Err(error) => {
                log::error!(
                    "Logic evaluation failed for {}: {error}",
                    media_types[index]
                );
                EvaluatedEntity::default()
            }
        })
        .collect())
}

/// Reloads the config and records what the load cost.
///
/// The load runs discovery too, so it overstates what a worker VM open costs.
/// That keeps the gate on the actor's warm VM, which is the safe direction: a
/// pass that stays on the actor is never slower than it has to be by more than
/// one VM open.
pub(crate) fn reload_and_record_boot(
    actor: &LuaActor,
    cost: &PoolCost,
) -> Result<ConfigSnapshot> {
    let started = Instant::now();
    let snapshot = actor.reload()?;
    cost.record_boot(started.elapsed());

    Ok(snapshot)
}

/// Prepares a reload and records what the load cost.
pub(crate) fn prepare_reload_and_record_boot(
    actor: &LuaActor,
    cost: &PoolCost,
) -> Result<(u64, ConfigSnapshot)> {
    let started = Instant::now();
    let prepared = actor.prepare_reload()?;
    cost.record_boot(started.elapsed());

    Ok(prepared)
}

/// One request per indexed input, in the same order.
pub(crate) fn requests_from_inputs(inputs: &[EvaluationInput]) -> Vec<EvaluationRequest> {
    inputs
        .iter()
        .map(|input| EvaluationRequest {
            media_type: Arc::clone(&input.media_type),
            read_chunks: Arc::clone(&input.read_chunks),
        })
        .collect()
}

/// One request per parsed entity, in the same order.
pub(crate) fn requests_from_parsed(parsed: &[ParsedEntity]) -> Vec<EvaluationRequest> {
    parsed
        .iter()
        .map(|parsed| EvaluationRequest {
            media_type: Arc::from(parsed.entity.media_type.as_str()),
            read_chunks: Arc::clone(&parsed.entity.chunks.reads),
        })
        .collect()
}
