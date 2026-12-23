//! The concrete media engine: one `init.lua`, its discovered roots and the
//! synchronous update pipeline.
//!
//! The engine owns every media decision. It knows nothing about HTTP, Axum,
//! WebSocket payloads or the daemon's entity index. A caller supplies the VM
//! that evaluated `init.lua`, the scope to update and a sink for update events;
//! the engine returns typed outcomes instead of broadcasting anything.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use datamile_lock::EntityKey;
use datamile_logic::LogicManifest;

use crate::compiler::CompiledRoot;
use crate::config::{ActionNames, InterfaceDef, ServerConfig, default_port};
use crate::deps::{MediaShared, UpdateScope};
use crate::ingest::ParsedEntity;
use crate::load::{DiscoveredStandalone, load_discovered};
use crate::lua_vm::MediaVm;
use crate::schema::Discovery;
use crate::state::MediaState;
use crate::update::{ForceMode, PassOutcome, UpdateSink};
use crate::watcher::{WatchOutcome, resolve_watch};

/// Everything one config load resolves, in one place.
///
/// The daemon reads its paths, actions, schema and roots from here instead of
/// keeping a parallel copy of the same fields.
pub struct ConfigSnapshot {
    /// The `d.config` server block, with `port` already resolved.
    pub server: ServerConfig,
    pub state_root: PathBuf,
    /// Every file the config read, plus `init.lua` itself, watched for changes.
    pub dependencies: Vec<PathBuf>,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionNames,
    pub manifest: LogicManifest,
    /// Every registered `d.media` init directory, watched recursively.
    pub watch_roots: Vec<PathBuf>,
    /// The schema and the roots discovery found.
    pub state: MediaState,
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

    /// Re-reads the config, re-runs discovery and swaps the media state.
    ///
    /// The returned VM already evaluated `init.lua`. The caller keeps it for
    /// logic evaluation, discovery and actions, so the config runs once.
    pub fn load(&self) -> Result<(ConfigSnapshot, MediaVm)> {
        let (snapshot, vm) = self.prepare_load()?;
        self.install_state(&snapshot.state)?;

        Ok((snapshot, vm))
    }

    /// Re-reads the config and discovery without installing the media state.
    ///
    /// A reload prepares the snapshot and VM first, then calls
    /// [`Self::install_state`] only after every fallible step succeeds.
    pub fn prepare_load(&self) -> Result<(ConfigSnapshot, MediaVm)> {
        let config_path = self.config_path.clone();

        let DiscoveredStandalone {
            vm,
            evaluated,
            mut state,
            state_root,
            dependencies,
        } = load_discovered(&config_path)?;
        let actions = evaluated.actions;

        let watch_roots = state.init_dirs();
        let host = evaluated.config.server.host.clone();
        let port = default_port(evaluated.config.server.port);

        // `GET /api/identity` reports this path and every CLI compares it, so
        // the one canonical form is decided here, not on each request. The
        // loaded state carries it, so nothing keeps a second copy.
        state.config_path = match config_path.canonicalize() {
            Ok(path) => path,
            Err(error) => {
                log::warn!(
                    "failed to canonicalize '{}': {error}",
                    config_path.display()
                );
                config_path.clone()
            }
        };

        let snapshot = ConfigSnapshot {
            server: ServerConfig {
                host,
                port,
                allowed_origins: evaluated.config.server.allowed_origins,
            },
            state_root,
            dependencies,
            interfaces: evaluated.interfaces,
            actions,
            manifest: evaluated.manifest,
            watch_roots,
            state,
        };

        Ok((snapshot, vm))
    }

    /// Installs one prepared media state and rebuilds the external index.
    pub fn install_state(&self, state: &MediaState) -> Result<()> {
        self.shared.install(state)
    }

    /// The state the last load installed.
    pub fn state(&self) -> Result<MediaState> {
        self.current_state()?.context("Media state is not loaded")
    }

    /// Parses every lock file on disk for the loaded config, one at a time.
    ///
    /// This is the rebuild path: it reads what the compilers already wrote and
    /// yields pure records, so the caller can replace its index from scratch. A
    /// caller that evaluates the whole set before it upserts holds every record
    /// until the pass ends. A missing or unreadable lock is skipped: a lock is
    /// never an input.
    pub fn scan_locks<'a>(
        &self,
        vm: &'a MediaVm,
    ) -> Result<impl Iterator<Item = ParsedEntity> + 'a> {
        let state = self.state()?;

        Ok(ScanLocks {
            state,
            vm,
            index: 0,
        })
    }

    /// Parses every lock the pass compiled into index records, one at a time.
    ///
    /// The records come in compile order, one per compiled root. Nothing here
    /// touches an entity index, so the caller owns it and decides what to do
    /// with each record.
    pub fn ingest<'a>(
        &self,
        outcome: &'a PassOutcome,
    ) -> Result<impl Iterator<Item = ParsedEntity> + 'a> {
        let state = self.state()?;

        // A missing schema fails before the first record, so the index never
        // takes half a pass and then stops.
        for compiled in &outcome.compiled {
            let media_type = compiled.media_type();
            if state.root_schema(media_type).is_none() {
                return Err(anyhow::anyhow!("no schema for '{media_type}'"));
            }
        }

        Ok(outcome.compiled.iter().map(move |compiled| {
            parse_compiled(&state, compiled)
                .expect("the schema was checked before the iterator was built")
        }))
    }

    /// Drops the state entries of roots the index refused.
    ///
    /// A kept entry would be trusted as clean, so the next pass must compile
    /// the root again.
    pub fn drop_state_entries(&self, media_type: &str, dirs: &[&Path]) -> Result<()> {
        let state = self.state()?;
        self.shared.remove_roots(&state, media_type, dirs)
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
    ///
    /// `indexed` is the caller's entity index and `vm` its long-lived VM, so
    /// this never reads an entity index and never opens a second VM.
    pub fn resolve_watch(
        &self,
        paths: &[PathBuf],
        config_dir: &Path,
        dependencies: &HashSet<PathBuf>,
        indexed: &BTreeSet<EntityKey>,
        vm: &MediaVm,
    ) -> Result<WatchOutcome> {
        resolve_watch(self, paths, config_dir, dependencies, indexed, vm)
    }

    /// Runs one synchronous pass over an already discovered root set.
    ///
    /// `state` is the snapshot discovery ran against, so the roots and the
    /// schemas they compile with always come from the same load. The pass
    /// compiles roots and records their state, but touches no entity index and
    /// sends no payload. The caller ingests the records and decides what to
    /// broadcast.
    pub fn run_discovered(
        &self,
        state: &MediaState,
        discovery: &Discovery,
        scope: &UpdateScope,
        force: ForceMode,
        jobs: Option<usize>,
        sink: &dyn UpdateSink,
    ) -> Result<PassOutcome> {
        crate::update::run_discovered(
            &self.shared,
            state,
            discovery,
            scope,
            force,
            jobs,
            sink,
        )
    }

    fn current_state(&self) -> Result<Option<MediaState>> {
        self.shared
            .state
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))
    }
}

/// One lock file at a time, read as the caller walks the roots.
///
/// The state is owned, so the iterator outlives the borrow of the engine and
/// only one parsed lock exists after each step.
struct ScanLocks<'a> {
    state: MediaState,
    vm: &'a MediaVm,
    index: usize,
}

impl Iterator for ScanLocks<'_> {
    type Item = ParsedEntity;

    fn next(&mut self) -> Option<ParsedEntity> {
        loop {
            let root = self.state.roots.get(self.index)?;
            self.index += 1;

            let lock_path = datamile_lock::lock_path(&root.dir, &root.media_type);
            let lock_json = match std::fs::read_to_string(&lock_path) {
                Ok(json) => json,
                // A root that was never compiled has no lock yet.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    log::warn!("cannot read {}: {error}", lock_path.display());
                    continue;
                }
            };
            let Some(schema) = self.state.root_schema(&root.media_type) else {
                continue;
            };

            match crate::ingest::parse_lock(
                &root.media_type,
                Arc::from(lock_json),
                schema,
                self.vm,
            ) {
                Ok(Some(entity)) => return Some(entity),
                Ok(None) => {}
                Err(error) => {
                    log::warn!("skipping {}: {error}", lock_path.display());
                }
            }
        }
    }
}

/// Turns one compiled root into an index record.
///
/// The caller checked every schema before it built the iterator, so the lookup
/// here only fetches the schema it already knows is present.
fn parse_compiled(state: &MediaState, compiled: &CompiledRoot) -> Result<ParsedEntity> {
    let schema = state
        .root_schema(compiled.media_type())
        .with_context(|| format!("no schema for '{}'", compiled.media_type()))?;

    Ok(crate::ingest::from_lock(
        &compiled.lock,
        Arc::clone(&compiled.lock_json),
        schema,
        compiled.chunks.clone(),
    ))
}
