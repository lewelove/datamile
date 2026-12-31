//! The **State entry** write and the **External index** it must agree with.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use datamile_lock::EntityKey;

use super::UpdateEvent;
use crate::compiler::CompiledRoot;
use crate::deps::{MediaShared, state_entries};
use crate::state::MediaState;

/// What the record step did: the entries it removed and the writes it failed.
#[derive(Default)]
pub struct StateCommit {
    /// The number of removed roots whose state entry was deleted.
    pub removed: usize,
    /// The number of roots whose state entry write failed.
    pub failed: usize,
}

/// Writes the state entries and the reverse index the watcher reads.
///
/// One write per media type, not one per root entity: a full pass over N roots
/// would otherwise load and save an N-entry file N times.
pub(crate) fn record_state(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    compiled: &[CompiledRoot],
    removals: &[EntityKey],
    on_event: &dyn Fn(&UpdateEvent),
) -> Result<StateCommit> {
    let mut recorded = StateCommit::default();

    shared.index_compiled(compiled);

    for (media_type, entries) in state_entries(compiled)? {
        let dirs: Vec<PathBuf> = entries.iter().map(|entry| entry.dir.clone()).collect();

        if let Err(e) = shared.record_roots(state, &media_type, entries) {
            for dir in dirs {
                on_event(&UpdateEvent::Failed {
                    media_type: media_type.clone(),
                    dir: Some(dir),
                    error: format!("failed to record the state file: {e}"),
                });
                recorded.failed += 1;
            }
        }
    }

    let mut by_type: BTreeMap<&str, Vec<&Path>> = BTreeMap::new();
    for key in removals {
        by_type
            .entry(key.media_type.as_str())
            .or_default()
            .push(key.dir.as_path());
    }
    shared.unindex_removed(removals);

    for (media_type, mut dirs) in by_type {
        dirs.sort();
        // A removal is reported only once the entry is really gone, or the next
        // pass would report the same root as removed again.
        match shared.remove_roots(state, media_type, &dirs) {
            Ok(()) => {
                for dir in dirs {
                    on_event(&UpdateEvent::Removed {
                        media_type: media_type.to_string(),
                        dir: dir.to_path_buf(),
                    });
                    recorded.removed += 1;
                }
            }
            Err(e) => {
                for dir in dirs {
                    on_event(&UpdateEvent::Failed {
                        media_type: media_type.to_string(),
                        dir: Some(dir.to_path_buf()),
                        error: format!("failed to record the state file: {e}"),
                    });
                    recorded.failed += 1;
                }
            }
        }
    }

    Ok(recorded)
}
