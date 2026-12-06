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
use crate::update::{ForceMode, PassResult, UpdateSink};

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
    pub(crate) state_root: PathBuf,
    pub(crate) dependencies: Vec<PathBuf>,
}

/// Loads `init.lua` only: no discovery, no schema check.
///
/// A command that may hand its work to a running daemon needs nothing more.
/// Discovery walks every media root, so doing it for a config the daemon
/// already loaded costs a full library walk for nothing.
pub fn load_config_only(config_path: &Path) -> Result<ConfigOnly> {
    let vm = MediaVm::new()?;
    let evaluated = vm.evaluate_config(config_path)?;

    Ok(ConfigOnly {
        vm,
        config: evaluated.config,
        interfaces: evaluated.interfaces,
    })
}

impl DiscoveredStandalone {
    /// Runs one local update pass over the discovered roots.
    ///
    /// The shared slot is built here, not at load time: a command that only
    /// previews a lock never needs the external index.
    pub fn run_update(
        &self,
        path: Option<PathBuf>,
        media_type: Option<&str>,
        force: ForceMode,
        jobs: Option<usize>,
        sink: &dyn UpdateSink,
    ) -> Result<PassResult> {
        let shared = Arc::new(MediaShared::default());
        shared.install(&self.state)?;

        crate::update::run_local(&shared, path, media_type, force, jobs, sink)
    }
}

/// Loads `init.lua`, validates the media schema and discovers every root.
///
/// It touches no shared lock, so a reload can run it inside a blocking task
/// before it swaps anything.
pub fn load_discovered(config_path: &Path) -> Result<DiscoveredStandalone> {
    let config_dir = config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let vm = MediaVm::new()?;
    let evaluated = vm.evaluate_config(config_path)?;
    let media = read_media_manifest(&vm)?;
    validate_media_schema(&media, &evaluated.manifest, &evaluated.actions)?;

    let discovery = discover_roots(&vm, &media, &config_dir)?;
    if let Some((media_type, error)) = discovery.failures.first() {
        return Err(anyhow::anyhow!(
            "media.root '{media_type}' discovery failed: {error}"
        ));
    }

    let cache_root = evaluated.config.storage.cache_root(&config_dir);
    let state_root = evaluated.config.storage.state_root(&config_dir);

    let mut dependencies = evaluated.dependencies.clone();
    dependencies.push(config_path.canonicalize().with_context(|| {
        format!("cannot resolve the config path: {}", config_path.display())
    })?);

    let state = MediaState {
        config_path: config_path.to_path_buf(),
        config_dir,
        cache_root,
        media,
        roots: discovery.roots,
        mpd: evaluated.config.mpd.clone(),
        compiler_jobs: evaluated.config.compiler.jobs,
    };

    Ok(DiscoveredStandalone {
        vm,
        state,
        evaluated,
        state_root,
        dependencies,
    })
}
