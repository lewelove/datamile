use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use anyhow::Result;
use datamile_fs::{SelfWrites, lock_mutex, lock_read, lock_write};
use datamile_lock::EntityKey;

use crate::compiler::CompiledRoot;
use crate::stat::{
    FileStat, RootState, RootStateFiles, RootStates, load_state, root_files, save_state,
};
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

/// Entries outside the root entity's own directory are external dependencies,
/// including the external paths that were missing after the last pass.
fn external_files(dir: &Path, entry: &RootState) -> Vec<PathBuf> {
    entry
        .files
        .keys()
        .chain(entry.missing.iter())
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

/// Shared engine state handed to the update and watcher pipelines.
pub struct MediaShared {
    state: RwLock<Option<MediaState>>,
    external_index: RwLock<ExternalIndex>,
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
    /// still freeze every state reader during each state file write.
    pub(crate) fn install(&self, state: &MediaState) {
        let index = rebuild_external_index(state);
        let mut external_index = lock_write(&self.external_index, "media external index");
        let mut slot = lock_write(&self.state, "media state");

        *slot = Some(state.clone());
        *external_index = index;
    }

    /// The loaded media state, or `None` before the first load.
    pub(crate) fn state(&self) -> Option<MediaState> {
        lock_read(&self.state, "media state").clone()
    }

    /// Every external file the reverse index knows.
    pub(crate) fn external_files(&self) -> Vec<PathBuf> {
        let index = lock_read(&self.external_index, "media external index");

        index.keys().cloned().collect()
    }

    /// The roots that own one external file, when the index knows it.
    pub(crate) fn external_owners(&self, path: &Path) -> Option<BTreeSet<EntityKey>> {
        let index = lock_read(&self.external_index, "media external index");

        index.get(path).cloned()
    }

    /// Adds every compiled root's external dependencies to the index.
    pub(crate) fn index_compiled(&self, compiled: &[CompiledRoot]) {
        let mut index = lock_write(&self.external_index, "media external index");

        for root in compiled {
            index_entity(&mut index, &root.key(), &root.dependencies);
        }
    }

    /// Drops every removed root from the external index.
    pub(crate) fn unindex_removed(&self, removals: &[EntityKey]) {
        let mut index = lock_write(&self.external_index, "media external index");

        for key in removals {
            unindex_entity(&mut index, key);
        }
    }
}

/// One pending state entry: the root entity's directory, its file map, and the
/// stat of the lock the pass wrote or verified.
pub(crate) struct StateEntry {
    pub(crate) dir: PathBuf,
    pub(crate) files: RootStateFiles,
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
                states.insert(entry.dir, entry.files.into_state(Some(entry.lock_stat)));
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

        let _guard = lock_mutex(&self.state_writer, "media state writer");

        let mut states = load_state(&path)?;
        mutate(&mut states);
        save_state(&states, &path)?;

        Ok(())
    }
}
