//! The **State entry** write and the **External index** it must agree with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_cache::EntityKey;

use super::{UpdateEvent, UpdateSink};
use crate::compiler::CompiledRoot;
use crate::deps::{MediaShared, index_entity, state_entries, unindex_entity};
use crate::state::MediaState;

/// What the record step did: the entries it removed and the writes it failed.
#[derive(Default)]
pub(super) struct Recorded {
    pub removed: usize,
    pub failed: usize,
}

/// Writes the state entries and the reverse index the watcher reads.
///
/// One write per media type, not one per root entity: a full pass over N roots
/// would otherwise load and save an N-entry file N times.
pub(super) fn record_state(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    compiled: &[CompiledRoot],
    removals: &[(String, PathBuf)],
    sink: &dyn UpdateSink,
) -> Recorded {
    let mut recorded = Recorded::default();

    let mut index = shared
        .external_index
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    for root in compiled {
        index_entity(
            &mut index,
            &EntityKey {
                media_type: root.media_type.clone(),
                dir: root.dir.clone(),
            },
            &root.dependencies,
        );
    }

    for (media_type, entries) in state_entries(compiled) {
        let dirs: Vec<PathBuf> = entries.iter().map(|(dir, ..)| dir.clone()).collect();

        if let Err(e) = shared.record_roots(state, &media_type, entries) {
            for dir in dirs {
                sink.event(&UpdateEvent::Failed {
                    media_type: media_type.clone(),
                    dir: Some(dir),
                    error: format!("failed to record the state file: {e}"),
                });
                recorded.failed += 1;
            }
        }
    }

    let mut by_type: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    for (media_type, dir) in removals {
        unindex_entity(
            &mut index,
            &EntityKey {
                media_type: media_type.clone(),
                dir: dir.clone(),
            },
        );
        by_type
            .entry(media_type.as_str())
            .or_default()
            .push(dir.as_path());
    }

    for (media_type, dirs) in by_type {
        // A removal is reported only once the entry is really gone, or the next
        // pass would report the same root as removed again.
        match shared.remove_roots(state, media_type, &dirs) {
            Ok(()) => {
                for dir in dirs {
                    sink.event(&UpdateEvent::Removed {
                        media_type: media_type.to_string(),
                        dir: dir.to_path_buf(),
                    });
                    recorded.removed += 1;
                }
            }
            Err(e) => {
                for dir in dirs {
                    sink.event(&UpdateEvent::Failed {
                        media_type: media_type.to_string(),
                        dir: Some(dir.to_path_buf()),
                        error: format!("failed to record the state file: {e}"),
                    });
                    recorded.failed += 1;
                }
            }
        }
    }

    recorded
}
