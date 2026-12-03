//! The concrete media engine: one `init.lua`, its discovered roots, the hot
//! reload watcher state and the serialized update pipeline.
//!
//! The engine owns every media decision. It knows nothing about HTTP, Axum,
//! WebSocket payloads or the server's `ServerState`. Callers hand it a
//! `LogicEngine` to fill, a scope to update and a sink for update events; the
//! engine returns typed outcomes instead of broadcasting anything.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_cache::EntityKey;
use datamile_logic::LogicEngine;
use datamile_lua_domain::{
    ActionCtx, ActionMap, DomainConfig, DomainLuaEngine, InterfaceDef, default_port,
};
use datamile_mpd::MpdConfig;
use tokio::sync::RwLock;
use tokio::sync::mpsc::Sender;

use crate::deps::{MediaShared, UpdateScope, rebuild_external_index};
use crate::schema::{discover_roots, read_media_manifest, validate_media_schema};
use crate::state::{MediaState, open_engine};
use crate::update::{UpdateOutcome, UpdateRequest, scope_for_request};
use crate::watcher::{WatchOutcome, resolve_watch};

/// Everything a config reload hands back to the caller that owns the daemon
/// state. The fields are the server-facing part of the loaded config.
pub struct ReloadOutcome {
    /// Every registered `d.media.root` `init` directory, watched recursively.
    pub watch_roots: Vec<PathBuf>,
    pub mpd: MpdConfig,
    pub cache_root: PathBuf,
    pub state_root: PathBuf,
    pub resolved_dependencies: Vec<PathBuf>,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionMap,
    /// Every media type declared by `d.media`, in declaration order.
    pub media_types: Vec<String>,
    pub config_dir: PathBuf,
    pub config_path: PathBuf,
    pub compiler_jobs: Option<usize>,
    pub host: String,
    pub allowed_origins: Vec<String>,
    pub port: u16,
}

/// The schema-driven media engine.
pub struct MediaEngine {
    shared: Arc<MediaShared>,
    /// The `init.lua` this engine loads. A hot reload re-reads exactly this
    /// file, so it never re-runs the command line search for a config.
    config_path: PathBuf,
}

impl MediaEngine {
    #[must_use]
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            shared: Arc::new(MediaShared::default()),
            config_path,
        }
    }

    #[must_use]
    pub fn shared(&self) -> Arc<MediaShared> {
        Arc::clone(&self.shared)
    }

    /// Rebuilds the entity index from the compiled locks on disk.
    pub fn scan_library(&self, logic: &mut LogicEngine) -> Result<()> {
        let state = self
            .current_state()?
            .context("Media state is not loaded; cannot scan")?;
        let engine = open_engine(&state)
            .context("Failed to open the media engine for scanning")?;

        logic.clear();

        for root in &state.roots {
            let lock_path = datamile_lock::lock_path(&root.dir, &root.media_type);
            let Ok(lock_json) = std::fs::read_to_string(&lock_path) else {
                continue;
            };
            let Some(schema) = state.root_schema(&root.media_type) else {
                continue;
            };

            let music_directory = state.mpd_base();
            let Some(parsed) = crate::ingest::parse_lock(
                &root.media_type,
                Arc::from(lock_json),
                schema,
                music_directory.as_deref(),
            )
            .ok()
            .flatten() else {
                continue;
            };

            let eval = parsed.evaluate(&engine);

            if let Err(e) =
                logic.upsert_entity(parsed.entity, parsed.playables, parsed.images, eval)
            {
                log::error!("Failed to index {}: {e}", root.dir.display());
            }
        }

        logic.build_cache();

        Ok(())
    }

    /// Re-reads the config, re-runs discovery and swaps the media state.
    ///
    /// A hot reload re-reads the path this engine was built with. It never
    /// re-runs path discovery, so the daemon keeps loading one config.
    pub fn reload(&self, logic: &mut LogicEngine) -> Result<ReloadOutcome> {
        self.reload_with_engine(logic).map(|(outcome, _)| outcome)
    }

    /// [`Self::reload`], plus the VM that already evaluated `init.lua`.
    ///
    /// A CLI that compiles in this process needs both: the discovered roots and
    /// the VM that produced them. Opening a second VM would run `init.lua`
    /// twice for the same result.
    pub fn reload_with_engine(
        &self,
        logic: &mut LogicEngine,
    ) -> Result<(ReloadOutcome, DomainLuaEngine)> {
        let config_path = self.config_path.clone();
        let config_dir = config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let LoadedConfig {
            engine,
            evaluated,
            actions,
            state,
            state_root,
            dependencies,
        } = Self::load_config(&config_path, &config_dir)?;

        let watch_roots = state.init_dirs();
        let media_types = state.media.roots_order.clone();
        let mpd = state.mpd.clone();
        let cache_root = state.cache_root.clone();
        let compiler_jobs = state.compiler_jobs;
        let host = evaluated.config.server.host.clone();
        let port = default_port(evaluated.config.server.port);

        // No persisted dependency graph: the reverse index is rebuilt from the
        // state files, which already hold the external entries.
        let external = rebuild_external_index(&state);
        *self
            .shared
            .external_index
            .write()
            .map_err(|_| anyhow::anyhow!("media external index lock is poisoned"))? =
            external;

        let evaluate = |media_type: &str, entity: &datamile_lock::EntityLock| {
            engine.evaluate_logic(media_type, entity)
        };
        logic.reload_manifest(&config_path, evaluated.manifest.clone(), &evaluate);

        *self
            .shared
            .state
            .write()
            .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))? = Some(state);

        Ok((
            ReloadOutcome {
                watch_roots,
                mpd,
                cache_root,
                state_root,
                resolved_dependencies: dependencies,
                interfaces: evaluated.interfaces,
                actions,
                media_types,
                config_dir,
                config_path,
                compiler_jobs,
                host,
                allowed_origins: evaluated.config.server.allowed_origins,
                port,
            },
            engine,
        ))
    }

    /// Reads `init.lua` for `d.config` only: no discovery, no schema check.
    ///
    /// A command that may hand its work to a running daemon needs nothing more.
    /// Discovery walks every media root, so doing it for a config the daemon
    /// already loaded costs a full library walk for nothing.
    pub fn bootstrap(config_path: &Path) -> Result<DomainConfig> {
        let engine = crate::state::media_vm()?;

        Ok(engine.evaluate_config(config_path)?.config)
    }

    /// Reads `init.lua`, validates the schema, runs discovery and builds the
    /// media state. It touches no shared lock, so a reload can run it inside a
    /// blocking task before it swaps anything.
    fn load_config(config_path: &Path, config_dir: &Path) -> Result<LoadedConfig> {
        let engine = crate::state::media_vm()?;
        let evaluated = engine.evaluate_config(config_path)?;
        let media = read_media_manifest(&engine)?;
        validate_media_schema(&media, &evaluated.manifest, &evaluated.actions)?;
        let actions = engine.resolve_actions(&evaluated.actions)?;

        let discovery = discover_roots(&engine, &media, config_dir)?;
        if let Some((media_type, error)) = discovery.failures.first() {
            return Err(anyhow::anyhow!(
                "media.root '{media_type}' discovery failed: {error}"
            ));
        }

        let cache_root = if evaluated.config.storage.cache.is_empty() {
            crate::state::default_cache_root()
        } else {
            datamile_fs::resolve_path(&evaluated.config.storage.cache, config_dir)
        };
        let state_root = if evaluated.config.storage.state.is_empty() {
            datamile_fs::expand_path("~/.local/share/datamile")
        } else {
            datamile_fs::resolve_path(&evaluated.config.storage.state, config_dir)
        };

        let mut dependencies = evaluated.dependencies.clone();
        dependencies.push(
            config_path
                .canonicalize()
                .unwrap_or_else(|_| config_path.to_path_buf()),
        );

        let state = MediaState {
            config_path: config_path.to_path_buf(),
            config_dir: config_dir.to_path_buf(),
            cache_root,
            media,
            roots: discovery.roots,
            mpd: evaluated.config.mpd.clone(),
            compiler_jobs: evaluated.config.compiler.jobs,
        };

        Ok(LoadedConfig {
            engine,
            evaluated,
            actions,
            state,
            state_root,
            dependencies,
        })
    }

    /// Runs one action against the loaded config. The caller owns the terminal
    /// and working directory, so this only evaluates Lua.
    pub fn execute_action(&self, name: &str, ctx: &ActionCtx) -> Result<()> {
        let state = self.current_state()?.context("Media state is not loaded")?;
        let engine = open_engine(&state)?;
        engine.execute_action(name, ctx)
    }

    /// Extra watch targets beyond the config dir and the media roots:
    /// `(recursive, non-recursive)`.
    pub fn extra_watch_dirs(&self) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
        let inits = self
            .current_state()?
            .map_or_else(Vec::new, |s| s.init_dirs());

        let index = self
            .shared
            .external_index
            .read()
            .map_err(|_| anyhow::anyhow!("media external index lock is poisoned"))?;

        let mut non_recursive = Vec::new();
        for dep_file in index.keys() {
            if !inits.iter().any(|init| dep_file.starts_with(init))
                && let Some(parent) = dep_file.parent()
            {
                non_recursive.push(parent.to_path_buf());
            }
        }
        drop(index);

        Ok((Vec::new(), non_recursive))
    }

    /// Resolves one batch of filesystem events into a typed outcome. The caller
    /// decides how to reload the config or run the update.
    pub fn resolve_watch(
        &self,
        paths: &[PathBuf],
        config_dir: &Path,
        dependencies: &std::collections::HashSet<PathBuf>,
        logic: &LogicEngine,
    ) -> Result<WatchOutcome> {
        resolve_watch(self, paths, config_dir, dependencies, logic)
    }

    /// Runs the scope a request asks for and returns what the caller must
    /// broadcast.
    pub async fn update(
        &self,
        logic: Arc<RwLock<LogicEngine>>,
        request: UpdateRequest,
        event_txs: Vec<Sender<String>>,
    ) -> Result<UpdateOutcome> {
        let force = crate::update::ForceMode::from(request.force);
        self.update_scope(
            logic,
            scope_for_request(&request),
            force,
            request.jobs,
            event_txs,
        )
        .await
    }

    /// Runs one already-resolved scope through the single serialized pipeline.
    pub async fn update_scope(
        &self,
        logic: Arc<RwLock<LogicEngine>>,
        scope: UpdateScope,
        force: crate::update::ForceMode,
        jobs: Option<usize>,
        event_txs: Vec<Sender<String>>,
    ) -> Result<UpdateOutcome> {
        crate::update::run_scope_update(
            Arc::clone(&self.shared),
            logic,
            scope,
            force,
            jobs,
            event_txs,
        )
        .await
    }

    fn current_state(&self) -> Result<Option<MediaState>> {
        self.shared
            .state
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))
    }
}

/// Everything `reload` reads before it swaps shared state.
struct LoadedConfig {
    engine: datamile_lua_domain::DomainLuaEngine,
    evaluated: datamile_lua_domain::EvaluatedDomainData,
    actions: ActionMap,
    state: MediaState,
    state_root: PathBuf,
    dependencies: Vec<PathBuf>,
}

/// Builds a request that forces one entity to recompile.
#[must_use]
pub fn force_entity_request(key: EntityKey) -> UpdateRequest {
    UpdateRequest {
        entities: vec![key],
        force: true,
        ..UpdateRequest::default()
    }
}
