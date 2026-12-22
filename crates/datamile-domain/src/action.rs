//! Runtime action types: one call, its targets and the locks they read.

use datamile_lock::{Locator, LockFile, Steps, parse_locator};
use datamile_logic::BytecodeChunk;
use serde::{Deserialize, Serialize};

/// One target as a request names it: the Media type, the Entity id, and an
/// optional path inside the Entity.
///
/// An omitted `steps` is `None`. A present list must be a valid `Steps` list,
/// and a present `null` is rejected before this type is built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionTarget {
    pub media: String,
    pub id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_steps",
        skip_serializing_if = "Option::is_none"
    )]
    pub steps: Option<Steps>,
}

fn deserialize_steps<'de, D>(deserializer: D) -> Result<Option<Steps>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Steps::deserialize(deserializer).map(Some)
}

impl ActionTarget {
    /// Checks the fields the wire type cannot check by itself.
    ///
    /// The Media type and id must be non-empty, and a present `steps` list must
    /// use valid step syntax. The Media type declaration and Entity existence
    /// are checked against the index later.
    pub fn validate(&self) -> Result<(), String> {
        if self.media.is_empty() {
            return Err("target media must not be empty".to_string());
        }
        if self.id.is_empty() {
            return Err("target id must not be empty".to_string());
        }
        if let Some(steps) = &self.steps {
            parse_locator(Locator::Steps(steps.clone()))
                .map_err(|error| format!("target steps: {error}"))?;
        }

        Ok(())
    }
}

/// One resolved target: its request fields plus the 1-based lock index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedActionTarget {
    pub media: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<Steps>,
    pub lock_index: usize,
}

/// The locks and target coordinates one delegated action call needs.
///
/// The locks are deduplicated by `(media, id)` in first-reference order, and
/// duplicate targets point at the same `lock_index`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionTargets {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ResolvedActionTarget>,
}

/// One lock table source for an action call.
///
/// A daemon uses the Entity's full-lock bytecode chunk. A CLI that resolved
/// targets through the daemon has the typed locks from the response.
#[derive(Debug, Clone)]
pub enum ActionLock {
    Lock(LockFile),
    Bytecode(BytecodeChunk),
}

/// One resolved action call: what to run on, with which options.
#[derive(Debug, Clone)]
pub struct ActionInput {
    pub locks: Vec<ActionLock>,
    pub targets: Vec<ResolvedActionTarget>,
    pub options: Vec<String>,
    pub isatty: bool,
}
