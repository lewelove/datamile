mod action;
mod audio;
mod bytecode;
mod compiler;
mod config;
mod deps;
mod digest;
mod engine;
mod evaluate;
mod ingest;
mod load;
mod lua_bridge;
mod lua_sort;
mod lua_state;
mod lua_vm;
mod mpd_action;
mod resolve;
mod schema;
mod session;
mod stat;
pub mod state;
pub mod update;
mod watcher;
pub mod worker_pool;

#[cfg(test)]
mod lua_tests;

#[cfg(test)]
mod tests;

pub use action::{
    ActionInput, ActionLock, ActionTarget, ActionTargets, ResolvedActionTarget,
};
pub use compiler::preview_root;
pub use config::{
    ActionNames, AllowedOrigin, DEFAULT_PORT, DomainConfig, InterfaceDef, ServerConfig,
    available_threads, default_port, validate_jobs,
};
pub use datamile_mpd::{MPD_COMMAND_METHOD, MpdCommand};
pub use digest::config_digest;
pub use engine::{ConfigSnapshot, MediaEngine};
pub use evaluate::{
    EvaluationRequest, evaluate_in_parallel, evaluate_on_vm, open_logic_vm,
};
pub use ingest::ParsedEntity;
pub use load::{
    ConfigOnly, DiscoveredStandalone, load_config_only, load_config_only_matching_digest,
    load_discovered,
};
pub use lua_vm::MediaVm;
pub use mpd_action::{
    MPD_CONNECTION_DOWN_ERROR, MPD_DISABLED_ERROR, MpdHost, ServiceState, run_mpd_call,
};
pub use resolve::resolve_config_path;
pub use schema::{DiscoveredRoot, Discovery};
pub use session::{
    PlayerSession, SessionCurrent, SessionItem, SessionObject, SessionView, build_session,
};

#[cfg(test)]
mod digest_tests;
#[cfg(test)]
mod session_tests;
pub use stat::{FileStat, RootState, RootStates, load_state, save_state};
pub use state::MediaState;
pub use update::{
    ForceMode, PassCompletion, PassOutcome, PassResult, StateCommit, UpdateEvent,
    UpdateScope, encode_line, log_event,
};
pub use watcher::WatchOutcome;
