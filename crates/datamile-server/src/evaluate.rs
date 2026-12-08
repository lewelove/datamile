//! The one logic evaluation path shared by reload, reset and startup.

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use datamile_domain::{EvaluationRequest, ParsedEntity, evaluate_batch, worker_count};
use datamile_logic::{EvaluatedEntity, EvaluationInput};

use crate::lua_actor::LuaActor;

/// Above this many entities, a full-index pass opens a worker pool.
///
/// The pool pays one config load per worker. Below this count that startup cost
/// is larger than the per-entity work the pool saves, so the actor's warm VM is
/// cheaper.
pub(crate) const PARALLEL_THRESHOLD: usize = 128;

/// Evaluates every request and returns one result per request, in order.
///
/// A large batch runs on a worker pool. A small batch, or `jobs == 1`, runs as
/// one command on the actor's warm VM. A failed entity is logged and becomes an
/// empty evaluation. A failed worker or a missing VM fails the whole pass, so a
/// broken configuration cannot look like a successful reload.
pub(crate) fn evaluate_requests(
    actor: &LuaActor,
    config_path: &Path,
    jobs: Option<usize>,
    requests: Vec<EvaluationRequest>,
) -> Result<Vec<EvaluatedEntity>> {
    let count = requests.len();
    if count == 0 {
        return Ok(Vec::new());
    }

    let workers = worker_count(jobs);
    let media_types: Vec<Arc<str>> = requests
        .iter()
        .map(|request| Arc::clone(&request.media_type))
        .collect();

    let results = if count > PARALLEL_THRESHOLD && workers > 1 {
        evaluate_batch(config_path, &requests, jobs)?
    } else {
        actor.evaluate_logic_batch(requests)?
    };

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

/// One request per indexed input, in the same order.
pub(crate) fn requests_from_inputs(inputs: &[EvaluationInput]) -> Vec<EvaluationRequest> {
    inputs
        .iter()
        .map(|input| EvaluationRequest {
            media_type: Arc::clone(&input.media_type),
            raw_json: Arc::clone(&input.raw_json),
        })
        .collect()
}

/// One request per parsed entity, in the same order.
pub(crate) fn requests_from_parsed(parsed: &[ParsedEntity]) -> Vec<EvaluationRequest> {
    parsed
        .iter()
        .map(|parsed| EvaluationRequest {
            media_type: Arc::from(parsed.entity.media_type.as_str()),
            raw_json: Arc::clone(&parsed.entity.raw_json),
        })
        .collect()
}
