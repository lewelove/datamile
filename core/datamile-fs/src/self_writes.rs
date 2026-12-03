use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// Paths this process writes itself. A filesystem watcher drains the set, so a
/// write of its own output never looks like a user edit.
#[derive(Default)]
pub struct SelfWrites(Mutex<HashSet<PathBuf>>);

impl SelfWrites {
    /// Records a path the caller is about to write.
    pub fn record(&self, path: &Path) {
        self.paths().insert(path.to_path_buf());
    }

    /// Removes a path and says whether it was recorded.
    pub fn forget(&self, path: &Path) -> bool {
        self.paths().remove(path)
    }

    /// One place for the poison rule: a panicked writer left the set sound, so
    /// a poisoned lock must stop the process instead of being ignored.
    fn paths(&self) -> MutexGuard<'_, HashSet<PathBuf>> {
        self.0.lock().expect("self-writes lock poisoned")
    }
}
