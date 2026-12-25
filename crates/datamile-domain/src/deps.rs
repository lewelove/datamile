use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use anyhow::Result;
use datamile_fs::SelfWrites;
use datamile_lock::EntityKey;

use crate::compiler::CompiledRoot;
use crate::stat::{FileStat, RootState, RootStates, load_state, root_files, save_state};
use crate::state::MediaState;

/// Reverse index `external file -> root entities that read it`, rebuilt at boot
/// from the state files and kept in memory for the watcher. Nothing on disk
/// duplicates it.
pub type ExternalIndex = BTreeMap<PathBuf, BTreeSet<EntityKey>>;

/// Rebuilds the reverse index by reading every media root's state file.
#[must_use]
pub fn rebuild_external_index(state: &MediaState) -> ExternalIndex {
    let mut index = ExternalIndex::new();

    for (media_type, init) in state.media_roots() {
        let path = crate::state::state_path(
            &state.cache_root,
            &state.config_path,
            &media_type,
            &init,
        );
        let Ok(states) = load_state(&path) else {
            continue;
        };
        for (dir, entry) in &states {
            let key = EntityKey {
                media_type: media_type.clone(),
                dir: dir.clone(),
            };
            for file in external_files(&key.dir, entry) {
                index.entry(file).or_default().insert(key.clone());
            }
        }
    }

    index
}

/// Entries outside the root entity's own directory are external dependencies.
fn external_files(dir: &Path, entry: &RootState) -> Vec<PathBuf> {
    entry
        .files
        .keys()
        .filter(|path| !path.starts_with(dir))
        .cloned()
        .collect()
}

pub(crate) fn index_entity(
    index: &mut ExternalIndex,
    key: &EntityKey,
    external: &[PathBuf],
) {
    unindex_entity(index, key);
    for file in external {
        index.entry(file.clone()).or_default().insert(key.clone());
    }
}

pub(crate) fn unindex_entity(index: &mut ExternalIndex, key: &EntityKey) {
    index.retain(|_, keys| {
        keys.remove(key);
        !keys.is_empty()
    });
}

/// What one update pass must cover: every root, a set of Entity keys, or a
/// removal scope over vanished and affected directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateScope {
    All,
    Removal { paths: HashSet<PathBuf> },
    Entities(BTreeSet<EntityKey>),
}

impl UpdateScope {
    /// Coalesces a queued request into this one, keeping the narrowest scope
    /// that covers both.
    pub fn merge(&mut self, other: Self) {
        // The placeholder is never read: it only hands `merged` both sides by
        // value.
        *self = merged(std::mem::replace(self, Self::All), other);
    }
}

/// Two scopes of one shape stay narrow, and any mix that cannot be represented
/// widens to an all-root pass, which covers both.
fn merged(existing: UpdateScope, incoming: UpdateScope) -> UpdateScope {
    match (existing, incoming) {
        (
            UpdateScope::Removal {
                paths: mut existing,
            },
            UpdateScope::Removal { paths: incoming },
        ) => {
            existing.extend(incoming);
            UpdateScope::Removal { paths: existing }
        }

        (UpdateScope::Entities(mut existing), UpdateScope::Entities(incoming)) => {
            existing.extend(incoming);
            UpdateScope::Entities(existing)
        }

        _ => UpdateScope::All,
    }
}

/// Shared engine state handed to the update and watcher pipelines.
pub struct MediaShared {
    pub(crate) state: RwLock<Option<MediaState>>,
    pub(crate) external_index: RwLock<ExternalIndex>,
    pub(crate) active_writes: SelfWrites,
    /// One writer per state file: the pass and the watcher both submit through
    /// here instead of loading, mutating and saving on their own.
    state_writer: Mutex<()>,
}

impl Default for MediaShared {
    fn default() -> Self {
        Self {
            state: RwLock::new(None),
            external_index: RwLock::new(ExternalIndex::new()),
            active_writes: SelfWrites::default(),
            state_writer: Mutex::new(()),
        }
    }
}

impl MediaShared {
    /// Installs one loaded state and rebuilds the external index from it.
    ///
    /// The slots have separate locks. `install` takes both before it writes, so
    /// a reader that blocks on either lock wakes to a matched pair. The watcher
    /// and `extra_watch_dirs` read the state first and the index second, so a
    /// swap in between can still leave them with a mix. That costs at most one
    /// stale watch target until the next event. One lock for both slots would
    /// remove the window, but `record_state` holds the index lock across a
    /// state file write, so it would also freeze every state reader for that
    /// long.
    pub(crate) fn install(&self, state: &MediaState) -> Result<()> {
        let index = rebuild_external_index(state);
        let mut external_index = self
            .external_index
            .write()
            .map_err(|_| anyhow::anyhow!("media external index lock is poisoned"))?;
        let mut slot = self
            .state
            .write()
            .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))?;

        *slot = Some(state.clone());
        *external_index = index;

        Ok(())
    }
}

/// The fingerprints of one root entity: its walked files plus the external ones.
pub(crate) type RootFiles = BTreeMap<PathBuf, FileStat>;

/// One pending state entry: the root entity's directory, its file map, and the
/// stat of the lock the pass wrote or verified.
pub(crate) struct StateEntry {
    pub(crate) dir: PathBuf,
    pub(crate) files: RootFiles,
    pub(crate) lock_stat: FileStat,
}

/// Pending state entries, grouped by media type.
pub(crate) type StateEntries = BTreeMap<String, Vec<StateEntry>>;

/// The state entries for a batch of compiled roots, grouped by media type, so
/// one write covers every root of a media type instead of one write per root.
///
/// The file maps are built here, outside the writer lock, so the walks do not
/// hold it.
pub(crate) fn state_entries(compiled: &[CompiledRoot]) -> Result<StateEntries> {
    let mut grouped = StateEntries::new();

    for root in compiled {
        grouped
            .entry(root.media_type().to_string())
            .or_default()
            .push(StateEntry {
                dir: root.dir.clone(),
                files: root_files(&root.dir, &root.dependencies)?,
                lock_stat: root.lock_stat,
            });
    }

    Ok(grouped)
}

impl MediaShared {
    /// Records a batch of compiled root entities of one media type with a single
    /// load and save of that media type's state file.
    ///
    /// Each entry replaces the root entity's whole `files` map, so nothing is
    /// carried over from the previous pass.
    pub(crate) fn record_roots(
        &self,
        state: &MediaState,
        media_type: &str,
        entries: Vec<StateEntry>,
    ) -> Result<()> {
        self.write_state(state, media_type, |states| {
            for entry in entries {
                let state = RootState {
                    files: entry.files,
                    lock_stat: Some(entry.lock_stat),
                };
                states.insert(entry.dir, state);
            }
        })
    }

    /// Drops a batch of root entity state entries. Their lock files are left
    /// alone.
    pub(crate) fn remove_roots(
        &self,
        state: &MediaState,
        media_type: &str,
        dirs: &[&Path],
    ) -> Result<()> {
        self.write_state(state, media_type, |states| {
            for dir in dirs {
                states.remove(*dir);
            }
        })
    }

    fn write_state(
        &self,
        state: &MediaState,
        media_type: &str,
        mutate: impl FnOnce(&mut RootStates),
    ) -> Result<()> {
        let Some(init) = state.init_of(media_type) else {
            anyhow::bail!("media type '{media_type}' has no init");
        };
        let path = crate::state::state_path(
            &state.cache_root,
            &state.config_path,
            media_type,
            &init,
        );

        let _guard = self
            .state_writer
            .lock()
            .map_err(|_| anyhow::anyhow!("state writer lock is poisoned"))?;

        let mut states = load_state(&path)?;
        mutate(&mut states);
        save_state(&states, &path)?;

        Ok(())
    }
}
