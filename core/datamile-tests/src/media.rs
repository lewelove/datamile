//! Public media-engine entrypoints for the integration tests.
//!
//! Every helper here calls the same functions a CLI or the daemon calls. A test
//! never reaches into a `pub(crate)` seam to compile, load state or run a pass.

use std::path::Path;

use anyhow::{Context, Result};
use datamile_logic::LogicEngine;
use datamile_lua_domain::{DomainLuaEngine, LogicManifest};
use datamile_media::MediaEngine;
use serde_json::Value;

use crate::TestEnv;

/// Evaluates `env`'s `init.lua` on a VM with the media DSL installed.
///
/// The returned VM is what `preview_root` and the `d.fs` readers run on, so a
/// test can compile a root and then call a reader on the same VM.
pub fn engine(env: &TestEnv) -> Result<DomainLuaEngine> {
    let engine = datamile_media::media_vm()?;
    engine
        .evaluate_config(&env.config_path())
        .context("evaluate init.lua")?;
    Ok(engine)
}

/// Compiles `root` through the public preview entrypoint and returns its lock
/// as JSON.
///
/// Preview renders images into the cache but never writes the lock, so a test
/// that asserts lock bytes on disk must run an update pass instead.
pub fn preview_lock(env: &TestEnv, media_type: &str, root: &Path) -> Result<Value> {
    let raw = preview_lock_json(env, media_type, root)?;
    serde_json::from_str(&raw).context("lock json")
}

/// [`preview_lock`] without parsing, for tests that assert on the raw text.
pub fn preview_lock_json(env: &TestEnv, media_type: &str, root: &Path) -> Result<String> {
    let engine = engine(env)?;
    let raw = datamile_media::preview_root(&engine, media_type, root, env.cache())?;
    Ok(raw.to_string())
}

/// Loads `env`'s config the way a daemon does, so `run_local` can run a pass.
///
/// The returned engine owns the shared media state. Call `engine.shared()` and
/// pass it to `datamile_media::update::run_local`.
pub fn media_engine(env: &TestEnv) -> Result<MediaEngine> {
    let engine = MediaEngine::new(env.config_path());
    let mut logic = LogicEngine::new(env.config_path(), LogicManifest::default());
    engine.reload(&mut logic).context("reload init.lua")?;
    Ok(engine)
}
