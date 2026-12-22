//! Opaque Lua bytecode handles stored in the Entity index.
//!
//! A chunk is immutable bytes produced by the running `LuaJIT` build. The logic
//! layer never interprets the bytes; it only stores them and hands them to a
//! VM. Keeping the bytes behind one small type keeps Lua types out of this
//! crate.

use std::collections::BTreeMap;
use std::sync::Arc;

/// Immutable Lua bytecode for one Entity read or its full Lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BytecodeChunk(Arc<[u8]>);

impl BytecodeChunk {
    /// Wraps bytecode bytes in one shareable handle.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self(Arc::from(bytes))
    }

    /// The raw bytecode bytes a VM loads.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// One Entity's bytecode: its full-lock chunk and its read chunks.
///
/// The full-lock chunk always exists because Actions can name any well-formed
/// path. The read chunks are keyed by the lock-rooted read locator text that
/// Logic units declare, so a unit hook looks up the same text it wrote.
#[derive(Clone, Debug)]
pub struct EntityChunks {
    pub full_lock: BytecodeChunk,
    pub reads: Arc<BTreeMap<String, BytecodeChunk>>,
}

impl EntityChunks {
    /// Builds one Entity's chunk set from the full-lock chunk and read chunks.
    #[must_use]
    pub fn new(full_lock: BytecodeChunk, reads: BTreeMap<String, BytecodeChunk>) -> Self {
        Self {
            full_lock,
            reads: Arc::new(reads),
        }
    }
}
