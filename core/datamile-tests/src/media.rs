//! Public media-engine entrypoints for the integration tests.
//!
//! Every helper here calls the same functions a CLI or the daemon calls. A test
//! never reaches into a `pub(crate)` seam to compile, load state or run a pass.

use std::path::Path;

use anyhow::{Context, Result};
use datamile_logic::{LogicEngine, LogicManifest};
use datamile_media::{ConfigOnly, MediaEngine};
use serde_json::Value;

use crate::TestEnv;

/// Number of cached object blobs under `<cache_root>/objects/`.
pub fn object_count(cache: &Path) -> Result<usize> {
    let dir = cache.join("objects");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    Ok(entries.count())
}

/// The standard single-album schema with `decls` appended.
#[must_use]
pub fn album_schema(env: &TestEnv, decls: &str) -> String {
    format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }} }})
        local album = d.media.root("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        {decls}
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    )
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
    let loaded = datamile_media::load_config_only(&env.config_path())?;
    let raw = datamile_media::preview_root(&loaded.vm, media_type, root, env.cache())?;
    Ok(raw.to_string())
}

/// Compiles `root` on a config the caller already loaded, so two calls share
/// one host and its per-entity memo.
pub fn preview_lock_on(
    loaded: &ConfigOnly,
    env: &TestEnv,
    media_type: &str,
    root: &Path,
) -> Result<Value> {
    let raw = datamile_media::preview_root(&loaded.vm, media_type, root, env.cache())?;
    serde_json::from_str(&raw).context("lock json")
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

/// QOI header fields of one master file.
pub struct QoiHeader {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
}

/// Reads the QOI header of `path`.
pub fn qoi_header(path: &Path) -> Result<QoiHeader> {
    let bytes = std::fs::read(path)?;
    anyhow::ensure!(
        bytes.len() >= 14,
        "{} is too short for a QOI header",
        path.display()
    );
    anyhow::ensure!(
        &bytes[..4] == b"qoif",
        "{} is not a QOI file",
        path.display()
    );

    Ok(QoiHeader {
        width: u32::from_be_bytes(bytes[4..8].try_into().expect("four width bytes")),
        height: u32::from_be_bytes(bytes[8..12].try_into().expect("four height bytes")),
        channels: bytes[12],
    })
}
