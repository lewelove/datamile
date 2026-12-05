use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use datamile_mpd::MpdConfig;

use crate::lua_vm::MediaVm;
use crate::schema::{DiscoveredRoot, Discovery, MediaManifest, MediaRootSchema};
use crate::stat::calculate_path_hash;

pub(crate) const MEDIA_LUA: &str = include_str!("media.lua");
pub(crate) const COMPILE_ROOT_LUA: &str = include_str!("compile_root.lua");

/// Everything loaded from `init.lua` plus the discovered roots.
#[derive(Clone)]
pub struct MediaState {
    pub config_path: PathBuf,
    pub(crate) config_dir: PathBuf,
    pub cache_root: PathBuf,
    pub(crate) media: MediaManifest,
    pub roots: Vec<DiscoveredRoot>,
    pub(crate) mpd: MpdConfig,
    pub(crate) compiler_jobs: Option<usize>,
}

impl MediaState {
    /// Runs `select` for every declared media root on a caller-supplied VM.
    ///
    /// The VM already evaluated `init.lua`, so one VM serves discovery,
    /// logic evaluation and actions without a second config load.
    pub fn discover(&self, vm: &MediaVm) -> Result<Discovery> {
        crate::schema::discover_roots(vm, &self.media, &self.config_dir)
    }

    /// The directory holding `init.lua`; relative storage paths resolve
    /// against it.
    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Every media type the config declares, in declaration order.
    #[must_use]
    pub fn media_types(&self) -> &[String] {
        &self.media.roots_order
    }

    /// `mpd`, with its environment overrides already applied.
    #[must_use]
    pub fn mpd(&self) -> &MpdConfig {
        &self.mpd
    }

    /// `compiler.jobs`; `None` means the available parallelism.
    #[must_use]
    pub fn compiler_jobs(&self) -> Option<usize> {
        self.compiler_jobs
    }

    #[must_use]
    pub(crate) fn root_schema(&self, media_type: &str) -> Option<&MediaRootSchema> {
        self.media.roots.get(media_type)
    }

    /// `(media type, canonical init)` for every declared media root, whether or
    /// not `select` currently returns any root entity. Removal needs the ones
    /// that return none.
    #[must_use]
    pub(crate) fn media_roots(&self) -> Vec<(String, PathBuf)> {
        self.media
            .roots_order
            .iter()
            .filter_map(|media_type| {
                let init = self.media.roots.get(media_type)?.init.as_deref()?;
                let init = datamile_fs::resolve_path(init, &self.config_dir);
                Some((media_type.clone(), canonical(&init)))
            })
            .collect()
    }

    /// Canonical `init` of one media root, needed to find its state file.
    #[must_use]
    pub(crate) fn init_of(&self, media_type: &str) -> Option<PathBuf> {
        self.media_roots()
            .into_iter()
            .find(|(name, _)| name == media_type)
            .map(|(_, init)| init)
    }

    /// Every declared `init`, not only the ones that discovered something, so
    /// an empty library still watches for a first entity.
    #[must_use]
    pub(crate) fn init_dirs(&self) -> Vec<PathBuf> {
        let mut inits: Vec<PathBuf> = self
            .media_roots()
            .into_iter()
            .map(|(_, init)| init)
            .collect();
        inits.sort();
        inits.dedup();
        inits
    }

    /// Base for playable URIs, resolved the same way the locks' paths were.
    #[must_use]
    pub(crate) fn mpd_base(&self) -> Option<PathBuf> {
        let raw = self.mpd.music_directory.as_deref()?;
        let path = datamile_fs::resolve_path(raw, &self.config_dir);
        Some(path.canonicalize().unwrap_or(path))
    }
}

/// Opens a Lua VM with the whole DSL installed and `init.lua` evaluated.
pub(crate) fn open_engine(state: &MediaState) -> Result<MediaVm> {
    let vm = MediaVm::new()?;
    vm.evaluate_config(&state.config_path)
        .context("Failed to evaluate init.lua for the media engine")?;

    Ok(vm)
}

/// Durable state is namespaced by config path, so two configs never share a
/// state file even when they share a cache root and an `init`.
#[must_use]
pub(crate) fn config_cache_dir(cache_root: &Path, config_path: &Path) -> PathBuf {
    cache_root
        .join("configs")
        .join(calculate_path_hash(&canonical(config_path)))
}

/// The state file for one media root: one per `(config, media type, init)`.
#[must_use]
pub(crate) fn state_path(
    cache_root: &Path,
    config_path: &Path,
    media_type: &str,
    init: &Path,
) -> PathBuf {
    config_cache_dir(cache_root, config_path)
        .join("roots")
        .join(media_type)
        .join(calculate_path_hash(&canonical(init)))
        .join("state.json")
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
