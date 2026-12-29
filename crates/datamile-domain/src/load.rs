//! The two load entrypoints a CLI needs.
//!
//! Both evaluate `init.lua` on one [`MediaVm`]. The difference is how far they
//! go: config-only stops at the config, discovered also runs Phase 0 and
//! Phase 1. Neither builds an entity index, because a CLI that compiles or
//! runs an action never queries the entity index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::config::{DomainConfig, InterfaceDef};
use crate::deps::MediaShared;
use crate::lua_vm::{EvaluatedDomainData, MediaVm};
use crate::schema::{discover_roots, read_media_manifest, validate_media_schema};
use crate::state::MediaState;
use crate::update::{ForceMode, PassResult, UpdateEvent};

/// A VM with `init.lua` evaluated and nothing discovered.
pub struct ConfigOnly {
    pub vm: MediaVm,
    pub config: DomainConfig,
    pub interfaces: HashMap<String, InterfaceDef>,
}

/// A VM with `init.lua` evaluated, Phase 0 passed and Phase 1 discovery run.
///
/// A CLI reads `vm` and `state`. The rest is what a reload needs before it
/// swaps anything, so it stays inside the crate.
pub struct DiscoveredStandalone {
    pub vm: MediaVm,
    pub state: MediaState,
    pub(crate) evaluated: EvaluatedDomainData,
    pub(crate) dependencies: Vec<PathBuf>,
}

/// Loads `init.lua` only: no discovery, no schema check.
///
/// A command that may hand its work to a running daemon needs nothing more.
/// Discovery walks every media root, so doing it for a config the daemon
/// already loaded costs a full library walk for nothing.
pub fn load_config_only(config_path: &Path) -> Result<ConfigOnly> {
    let mut vm = MediaVm::new()?;
    let evaluated = vm.evaluate_config(config_path)?;

    Ok(config_only(vm, evaluated))
}

/// Loads `init.lua` only and fails unless the directory digest matches.
///
/// The digest computed at the start of the load is the same value compared
/// with `expected_digest`, so no file can change between the check and the
/// configuration evaluation that reuses it.
pub fn load_config_only_matching_digest(
    config_path: &Path,
    expected_digest: &str,
) -> Result<ConfigOnly> {
    let mut vm = MediaVm::new()?;
    let evaluated = vm.evaluate_config_matching_digest(config_path, expected_digest)?;

    Ok(config_only(vm, evaluated))
}

fn config_only(vm: MediaVm, evaluated: EvaluatedDomainData) -> ConfigOnly {
    ConfigOnly {
        vm,
        config: evaluated.config,
        interfaces: evaluated.interfaces,
    }
}

impl DiscoveredStandalone {
    /// Runs one local update pass over the discovered roots.
    ///
    /// The shared slot is built here, not at load time: a command that only
    /// previews a lock never needs the external index.
    pub fn run_update(
        &self,
        force: ForceMode,
        jobs: Option<i64>,
        on_event: &dyn Fn(&UpdateEvent),
    ) -> Result<PassResult> {
        let shared = Arc::new(MediaShared::default());
        shared.install(&self.state)?;

        crate::update::run_local(&shared, force, jobs, on_event)
    }
}

/// Loads `init.lua`, validates the media schema and discovers every root.
///
/// It touches no shared lock, so a reload can run it inside a blocking task
/// before it swaps anything.
pub fn load_discovered(config_path: &Path) -> Result<DiscoveredStandalone> {
    let mut vm = MediaVm::new()?;
    let evaluated = vm.evaluate_config(config_path)?;
    let config_path = evaluated.config_path.clone();
    let config_dir = config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let media = read_media_manifest(&vm)?;
    validate_media_schema(&media)?;

    let discovery = discover_roots(&vm, &media)?;
    if let Some((media_type, error)) = discovery.failures.first() {
        return Err(anyhow::anyhow!(
            "d.media '{media_type}' discovery failed: {error}"
        ));
    }
    let inits = crate::schema::media_inits(&media)?;

    let cache_root = evaluated.config.storage.cache_root(&config_dir);

    let mut dependencies = evaluated.dependencies.clone();
    dependencies.push(config_path.canonicalize().with_context(|| {
        format!("cannot resolve the config path: {}", config_path.display())
    })?);

    let state = MediaState {
        config_path: config_path.clone(),
        config_dir,
        cache_root,
        media,
        inits,
        roots: discovery.roots,
        mpd: evaluated.config.mpd.clone(),
        compiler_jobs: evaluated.compiler_jobs,
    };

    Ok(DiscoveredStandalone {
        vm,
        state,
        evaluated,
        dependencies,
    })
}
