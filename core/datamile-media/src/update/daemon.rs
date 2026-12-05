//! The daemon pipeline: the queue, the ingest, the cache rebuild and the
//! per-type outcome the caller broadcasts.
//!
//! The engine never sends a WebSocket payload. It returns [`UpdateOutcome`],
//! and the server turns that into `MEDIA_UPDATED` messages.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_lock::EntityKey;
use datamile_logic::LogicEngine;
use tokio::sync::RwLock;

use super::compile::{Outcome, outcome_of};
use super::{
    CompositeSink, ForceMode, LogSink, MediaUpdate, PassOutcome, PassResult, StreamSink,
    UpdateEvent, UpdateOutcome, UpdateRequest, UpdateSink, canonical_or_self,
    emit_finished, run_pass,
};
use crate::deps::{MediaShared, PendingUpdate, UpdateScope};
use crate::state::{MediaState, open_engine};

/// One media type's changed entities: the refreshed dictionaries and the ids
/// that left the index.
#[derive(Default)]
struct TypeChanges {
    updated: HashMap<String, Box<serde_json::value::RawValue>>,
    removed: Vec<String>,
}

/// Every media type's changes for one pass.
type PerTypeUpdates = HashMap<String, TypeChanges>;

/// One entity that compiled but never entered the entity index.
struct Refused {
    key: EntityKey,
    /// The bucket the pass already counted it in.
    was: Outcome,
    error: String,
}

/// Ingests the compiled locks, and returns every entity the index refused with
/// the reason. A refused entity never reaches the index, so the caller must
/// report it and make the next pass compile it again.
fn ingest_outcome(
    state: &MediaState,
    logic: &mut LogicEngine,
    outcome: &PassOutcome,
) -> Result<(PerTypeUpdates, Vec<Refused>)> {
    let mut per_type = PerTypeUpdates::new();
    let mut refused = Vec::new();

    for key in &outcome.removed {
        if let Some(id) = logic.remove_entity_by_type_and_path(&key.media_type, &key.dir)
        {
            per_type
                .entry(key.media_type.clone())
                .or_default()
                .removed
                .push(id);
        }
    }

    let engine = open_engine(state)?;

    for compiled in &outcome.compiled {
        let key = compiled.key();
        let was = outcome_of(compiled, &outcome.known);

        // The compile ran against this same state snapshot, so a missing schema
        // is the only way this can fail.
        let media_type = compiled.media_type();
        let schema = state
            .root_schema(media_type)
            .with_context(|| format!("no schema for '{media_type}'"))?;
        let music_directory = state.mpd_base();
        let parsed = crate::ingest::from_lock(
            compiled.lock.clone(),
            Arc::clone(&compiled.lock_json),
            schema,
            music_directory.as_deref(),
        )?;

        let eval = parsed.evaluate(&engine);

        if let Err(e) =
            logic.upsert_entity(parsed.entity, parsed.playables, parsed.images, eval)
        {
            refused.push(Refused {
                key,
                was,
                error: e.to_string(),
            });
            continue;
        }

        // The index always takes the fresh data; only a changed lock is worth
        // telling clients about.
        if !outcome.changed.contains(&key) {
            continue;
        }

        let entry = per_type.entry(media_type.to_string()).or_default();
        if let Some(dict) = logic.entity_dict(media_type, compiled.id()) {
            entry
                .updated
                .insert(compiled.id().to_string(), dict.to_owned());
        }
    }

    logic.build_cache();
    Ok((per_type, refused))
}

fn shelves_for(logic: &LogicEngine, media_type: &str) -> HashMap<String, Vec<String>> {
    let mut shelves = HashMap::new();
    for (key, def) in &logic.manifest.shelves {
        if !datamile_logic::applies_to(&def.media, media_type) {
            continue;
        }
        shelves.insert(
            key.clone(),
            logic.request_shelf_view(
                media_type,
                key,
                None,
                datamile_logic::SortOrder::Forward,
            ),
        );
    }
    shelves
}

async fn run_update_pass(
    shared: Arc<MediaShared>,
    logic: Arc<RwLock<LogicEngine>>,
    pending: PendingUpdate,
) -> Result<UpdateOutcome> {
    let PendingUpdate {
        scope,
        force,
        jobs,
        event_txs,
    } = pending;

    // The journal always runs; each attached client adds one bounded stream.
    // The pass and the ingest both report through it, so it outlives the pass.
    let sinks: Arc<CompositeSink> = Arc::new(CompositeSink::new(
        std::iter::once(Arc::new(LogSink) as Arc<dyn UpdateSink>)
            .chain(
                event_txs
                    .into_iter()
                    .map(|tx| Arc::new(StreamSink::new(tx)) as Arc<dyn UpdateSink>),
            )
            .collect(),
    ));

    let shared_for_pass = Arc::clone(&shared);
    let pass_sinks = Arc::clone(&sinks);
    let outcome = tokio::task::spawn_blocking(move || {
        run_pass(
            &shared_for_pass,
            &scope,
            ForceMode::from(force),
            jobs,
            &*pass_sinks,
        )
    })
    .await??;

    let media_state = shared
        .state
        .read()
        .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))?
        .clone()
        .context("Media state is not loaded")?;

    let ingest_state = media_state.clone();
    let logic_for_ingest = Arc::clone(&logic);
    let (per_type, outcome, refused) = tokio::task::spawn_blocking(move || {
        let mut logic = logic_for_ingest.blocking_write();
        let ingested = ingest_outcome(&ingest_state, &mut logic, &outcome);
        drop(logic);
        match ingested {
            Ok((per_type, refused)) => (per_type, outcome, refused),
            // A broken ingest is every compiled entity's failure, so the retry
            // rule drops all of their state entries.
            Err(e) => {
                let refused = refuse_all(&outcome, &e.to_string());
                (PerTypeUpdates::new(), outcome, refused)
            }
        }
    })
    .await?;

    let mut result = outcome.result;
    report_refused(&shared, &media_state, &refused, &*sinks, &mut result);

    let mut updates = Vec::new();
    for (media_type, changes) in per_type {
        if changes.updated.is_empty() && changes.removed.is_empty() {
            continue;
        }
        let shelves = {
            let logic = logic.read().await;
            shelves_for(&logic, &media_type)
        };
        updates.push(MediaUpdate {
            media_type,
            updated: changes.updated,
            removed: changes.removed,
            shelves,
        });
    }

    emit_finished(&*sinks, &result);
    Ok(UpdateOutcome { result, updates })
}

/// Ends every stream that queued behind the failed pass. Without this, a
/// second `POST /api/update` would wait forever for a `Finished` line.
fn fail_queued(pending: PendingUpdate, error: &anyhow::Error) {
    let sinks: Vec<Arc<dyn UpdateSink>> = pending
        .event_txs
        .into_iter()
        .map(|tx| Arc::new(StreamSink::new(tx)) as Arc<dyn UpdateSink>)
        .collect();
    let sink = CompositeSink::new(sinks);

    sink.event(&UpdateEvent::Failed {
        media_type: "-".to_string(),
        dir: None,
        error: error.to_string(),
    });
    let result = PassResult {
        failed: 1,
        ..PassResult::default()
    };
    emit_finished(&sink, &result);
}

/// When the whole ingest fails, every compiled entity is refused for the same
/// reason.
fn refuse_all(outcome: &PassOutcome, error: &str) -> Vec<Refused> {
    outcome
        .compiled
        .iter()
        .map(|compiled| Refused {
            key: compiled.key(),
            was: outcome_of(compiled, &outcome.known),
            error: error.to_string(),
        })
        .collect()
}

/// Reports every entity the index refused, moves its count out of the bucket
/// the compile put it in, and drops its state entry so the next pass compiles it
/// again instead of trusting it as clean.
fn report_refused(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    refused: &[Refused],
    sink: &dyn UpdateSink,
    result: &mut PassResult,
) {
    // One state write per media type, as `record_state` does.
    let mut to_drop: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    for refused in refused {
        to_drop
            .entry(refused.key.media_type.as_str())
            .or_default()
            .push(refused.key.dir.as_path());
    }
    let mut drop_errors: BTreeMap<&str, String> = BTreeMap::new();
    for (media_type, dirs) in to_drop {
        if let Err(e) = shared.remove_roots(state, media_type, &dirs) {
            drop_errors.insert(media_type, e.to_string());
        }
    }

    for refused in refused {
        // A kept state entry would be trusted as clean, so a failed drop must
        // stay visible on the same line.
        let kept = drop_errors.get(refused.key.media_type.as_str());
        sink.event(&UpdateEvent::Failed {
            media_type: refused.key.media_type.clone(),
            dir: Some(refused.key.dir.clone()),
            error: kept.map_or_else(
                || refused.error.clone(),
                |e| format!("{}; its state entry is still there: {e}", refused.error),
            ),
        });
        result.failed += 1;

        // The compile already counted and announced it, so the stream shows an
        // `Added` line before this `Failed` one.
        // shortcut: outcome events fire during compile, before ingest. Upgrade
        // when the pass emits them after the record step instead.
        match refused.was {
            Outcome::Added => result.added = result.added.saturating_sub(1),
            Outcome::Updated => result.updated = result.updated.saturating_sub(1),
            Outcome::Unchanged => result.unchanged = result.unchanged.saturating_sub(1),
        }
    }
}

/// The scope a request asks for: explicit entity keys win, then a path, then
/// everything. Entity dirs are canonicalized so they compare equal to the
/// entity index keys.
#[must_use]
pub(crate) fn scope_for_request(request: &UpdateRequest) -> UpdateScope {
    if !request.entities.is_empty() {
        let entities = request
            .entities
            .iter()
            .map(|key| EntityKey {
                media_type: key.media_type.clone(),
                dir: canonical_or_self(&key.dir),
            })
            .collect();
        return UpdateScope::Entities(entities);
    }

    request
        .path
        .as_deref()
        .map(datamile_fs::expand_path)
        .map_or_else(
            || UpdateScope::All {
                media_type: request.media_type.clone(),
            },
            |path| UpdateScope::Paths {
                paths: HashSet::from([canonical_or_self(&path)]),
                media_type: request.media_type.clone(),
            },
        )
}

/// Runs one scope through the single serialized pipeline. The watcher submits
/// here too, so it never compiles or writes state on its own.
pub(crate) async fn run_scope_update(
    shared: Arc<MediaShared>,
    logic: Arc<RwLock<LogicEngine>>,
    scope: UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    event_txs: Vec<tokio::sync::mpsc::Sender<String>>,
) -> Result<UpdateOutcome> {
    let mut pending = PendingUpdate {
        scope,
        force: force == ForceMode::Force,
        jobs,
        event_txs,
    };

    {
        let mut lock = shared
            .update_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("update queue lock is poisoned"))?;
        if lock.is_running {
            if let Some(queued) = lock.pending.as_mut() {
                queued.scope.merge(pending.scope);
                queued.force |= pending.force;
                queued.jobs = pending.jobs.or(queued.jobs);
                queued.event_txs.extend(pending.event_txs);
            } else {
                lock.pending = Some(pending);
            }
            return Ok(UpdateOutcome::default());
        }
        lock.is_running = true;
    }

    let mut combined = UpdateOutcome::default();
    loop {
        let outcome =
            run_update_pass(Arc::clone(&shared), Arc::clone(&logic), pending).await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(e) => {
                // A failed pass must not leave the queue marked as running, or
                // every later update would sit in `pending` forever. A queued
                // request still gets its `Failed` and `Finished` lines, so an
                // HTTP stream ends instead of hanging.
                match shared.update_lock.lock() {
                    Ok(mut lock) => {
                        lock.is_running = false;
                        if let Some(queued) = lock.pending.take() {
                            drop(lock);
                            fail_queued(queued, &e);
                        }
                    }
                    Err(_) => log::error!(
                        "update queue lock is poisoned; later updates may stay queued"
                    ),
                }
                return Err(e);
            }
        };
        combined.result = outcome.result;
        combined.updates.extend(outcome.updates);

        let next = {
            let mut lock = shared
                .update_lock
                .lock()
                .map_err(|_| anyhow::anyhow!("update queue lock is poisoned"))?;
            lock.pending.take().map_or_else(
                || {
                    lock.is_running = false;
                    None
                },
                Some,
            )
        };

        let Some(next) = next else {
            break;
        };
        pending = next;
    }

    Ok(combined)
}
