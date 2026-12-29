use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::{LockGuard, lock_mutex};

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

    fn paths(&self) -> LockGuard<std::sync::MutexGuard<'_, HashSet<PathBuf>>> {
        lock_mutex(&self.0, "self-writes")
    }
}
