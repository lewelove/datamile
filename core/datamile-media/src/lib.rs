mod audio;
mod compiler;
mod deps;
mod engine;
mod ingest;
pub mod lua_bridge;
mod schema;
pub mod state;
pub mod update;
mod watcher;

#[cfg(test)]
mod tests;

pub use compiler::preview_root;
pub use engine::{MediaEngine, ReloadOutcome, force_entity_request};
pub use schema::DiscoveredRoot;
pub use state::{MediaState, open_engine};
pub use update::{
    ForceMode, LogSink, MediaUpdate, PassResult, UpdateEvent, UpdateOutcome,
    UpdateRequest, UpdateScope, UpdateSink,
};
pub use watcher::WatchOutcome;

/// Port used when the config leaves `server.port` at 0.
pub const DEFAULT_PORT: u16 = 8000;

/// `server.port` falls back to the default when configuration leaves it at 0.
#[must_use]
pub const fn default_port(configured: u16) -> u16 {
    if configured == 0 {
        return DEFAULT_PORT;
    }

    configured
}
