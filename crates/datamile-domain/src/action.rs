//! Runtime action types: one call, its targets and the locks they read.

use datamile_lock::{LockFile, PathStep};
use serde::{Deserialize, Serialize};

/// One place an action runs on.
///
/// `path` is the same 1-based step list a client sends, and `lock_index` is a
/// 1-based index into [`ActionInput::locks`]. Lua reads both without a
/// conversion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionTarget {
    pub media: String,
    pub id: String,
    pub path: Vec<PathStep>,
    pub lock_index: usize,
}

/// The locks and target coordinates one action call needs.
///
/// A daemon resolves the targets and hands this to a CLI. The locks are
/// deduplicated, so two targets in one entity share one lock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionTargets {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ActionTarget>,
}

/// One resolved action call: what to run on, with which options.
#[derive(Debug, Clone)]
pub struct ActionInput {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ActionTarget>,
    pub options: Vec<String>,
    pub isatty: bool,
}
