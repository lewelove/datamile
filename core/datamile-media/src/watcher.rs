//! Turns filesystem events into update scopes.
//!
//! The watcher resolves targets here and returns them to the caller; it never
//! compiles, writes state, reloads config or broadcasts on its own. The server
//! owns those steps, so this module stays free of HTTP and `ServerState`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;
use datamile_lock::EntityKey;

use crate::deps::{MediaShared, UpdateScope};
use crate::engine::MediaEngine;
use crate::lua_vm::MediaVm;
use crate::stat::{FileStat, RootStates, load_state};
use crate::state::{MediaState, state_path};
use crate::update::canonical_or_self;

/// What one batch of filesystem events asks the caller to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchOutcome {
    /// Nothing indexed was touched.
    Ignore,
    /// A config dependency changed, so reload the config and the logic.
    ReloadConfig,
    /// Media or external files changed, so run this scope.
    RunUpdate(UpdateScope),
}

/// Resolves one batch of paths against the loaded media state and the caller's
/// entity index.
///
/// `indexed` holds the entity keys the caller's index currently has and `vm`
/// is the VM that already evaluated `init.lua`, so this module never reads the
/// daemon's entity index and never opens a second VM.
pub fn resolve_watch(
    engine: &MediaEngine,
    paths: &[PathBuf],
    config_dir: &Path,
    dependencies: &HashSet<PathBuf>,
    indexed: &BTreeSet<EntityKey>,
    vm: &MediaVm,
) -> Result<WatchOutcome> {
    let shared = engine.shared();
    let relevant = drain_active_writes(&shared, paths);
    if relevant.is_empty() {
        return Ok(WatchOutcome::Ignore);
    }

    if relevant
        .iter()
        .any(|path| is_config_change(path, config_dir, dependencies))
    {
        // A config change reloads live state only. Locks are rebuilt by an
        // explicit `datamile update --force`, because most config edits
        // (actions, interfaces, logic) never touch the compile hooks.
        return Ok(WatchOutcome::ReloadConfig);
    }

    let Some(state) = shared
        .state
        .read()
        .map_err(|_| anyhow::anyhow!("media state lock is poisoned"))?
        .clone()
    else {
        return Ok(WatchOutcome::Ignore);
    };

    Ok(resolve_targets(&shared, &state, vm, indexed, &relevant)?
        .map_or(WatchOutcome::Ignore, WatchOutcome::RunUpdate))
}

/// The scope a set of changed paths asks for, or `None` when nothing indexed is
/// affected. Anything that may have removed an entity widens to a paths scope,
/// so the pass can report the removal instead of failing on a stale target.
pub(crate) fn resolve_targets(
    shared: &MediaShared,
    state: &MediaState,
    vm: &MediaVm,
    indexed: &BTreeSet<EntityKey>,
    paths: &[PathBuf],
) -> Result<Option<UpdateScope>> {
    let mut entities: BTreeSet<EntityKey> = BTreeSet::new();
    let mut vanished: HashSet<PathBuf> = HashSet::new();
    let states = load_root_states(state);

    for path in paths {
        let canon = canonical_or_self(path);
        if recorded_unchanged(shared, indexed, &states, &canon) {
            continue;
        }
        collect_external_dependencies(shared, &canon, &mut entities)?;
        collect_media_changes(
            state,
            vm,
            indexed,
            &canon,
            path,
            &mut entities,
            &mut vanished,
        );
    }

    if !vanished.is_empty() {
        // A paths scope carries no per-entity media type, so a batch that both
        // removed and edited widens to paths. A clean sibling in a shared dir
        // is still only verified, never recompiled.
        vanished.extend(entities.into_iter().map(|key| key.dir));
        return Ok(Some(UpdateScope::Paths {
            paths: vanished,
            media_type: None,
        }));
    }

    if entities.is_empty() {
        return Ok(None);
    }

    Ok(Some(UpdateScope::Entities(entities)))
}

/// Every media type's recorded root state, loaded once per batch.
fn load_root_states(state: &MediaState) -> BTreeMap<String, RootStates> {
    let mut loaded = BTreeMap::new();

    for (media_type, init) in state.media_roots() {
        let path = state_path(&state.cache_root, &state.config_path, &media_type, &init);
        if let Ok(states) = load_state(&path) {
            loaded.insert(media_type, states);
        }
    }

    loaded
}

/// Whether an event for `canon` carries no change: the file exists and every
/// root that contains it already recorded the same stat.
///
/// A save that writes data and then sets the file's metadata sends two events.
/// The first starts a pass whose state records the final stat, so the second
/// must not start a second pass.
fn recorded_unchanged(
    shared: &MediaShared,
    indexed: &BTreeSet<EntityKey>,
    states: &BTreeMap<String, RootStates>,
    canon: &Path,
) -> bool {
    let Ok(meta) = canon.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let Ok(stat) = FileStat::read(&meta) else {
        return false;
    };

    let mut roots = 0;

    for (media_type, root_states) in states {
        let Some(dir) = known_root_ancestor(indexed, media_type, canon) else {
            continue;
        };
        let recorded = root_states
            .get(&dir)
            .and_then(|entry| entry.files.get(canon));
        if recorded != Some(&stat) {
            return false;
        }
        roots += 1;
    }

    let Ok(index) = shared.external_index.read() else {
        return false;
    };
    if let Some(keys) = index.get(canon) {
        for key in keys {
            let recorded = states
                .get(&key.media_type)
                .and_then(|root_states| root_states.get(&key.dir))
                .and_then(|entry| entry.files.get(canon));
            if recorded != Some(&stat) {
                return false;
            }
            roots += 1;
        }
    }

    roots > 0
}

fn drain_active_writes(shared: &MediaShared, paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut relevant = Vec::new();
    for path in paths {
        let canon = canonical_or_self(path);
        if shared.active_writes.forget(&canon) || shared.active_writes.forget(path) {
            continue;
        }
        relevant.push(path.clone());
    }
    relevant
}

fn is_config_change(
    path: &Path,
    config_dir: &Path,
    dependencies: &HashSet<PathBuf>,
) -> bool {
    let canon = canonical_or_self(path);
    dependencies.contains(&canon)
        || dependencies.contains(path)
        || canon.starts_with(config_dir)
        || path.starts_with(config_dir)
}

/// External dependency hits read the reverse index directly: those entities are
/// already known, so nothing has to be resolved through `select`.
fn collect_external_dependencies(
    shared: &MediaShared,
    canon: &Path,
    entities: &mut BTreeSet<EntityKey>,
) -> Result<()> {
    let index = shared
        .external_index
        .read()
        .map_err(|_| anyhow::anyhow!("media external index lock is poisoned"))?;

    if let Some(keys) = index.get(canon) {
        entities.extend(keys.iter().cloned());
    }

    Ok(())
}

fn collect_media_changes(
    state: &MediaState,
    vm: &MediaVm,
    indexed: &BTreeSet<EntityKey>,
    canon: &Path,
    raw: &Path,
    entities: &mut BTreeSet<EntityKey>,
    vanished: &mut HashSet<PathBuf>,
) {
    for (media_type, init) in state.media_roots() {
        if !canon.starts_with(&init) && !raw.starts_with(&init) {
            continue;
        }

        if let Some(known) = known_root_ancestor(indexed, &media_type, canon) {
            handle_known_root(vm, &media_type, &known, entities, vanished);
            continue;
        }

        // A deleted path may itself be the ancestor of indexed roots.
        let deleted = !canon.exists();
        for key in indexed.iter().filter(|key| key.media_type == media_type) {
            if deleted && key.dir.starts_with(canon) {
                vanished.insert(canon.to_path_buf());
            }
        }

        let scan_dir = nearest_existing_dir(canon, &init);
        match select_roots(vm, &media_type, &scan_dir) {
            Ok(found) => {
                for dir in found {
                    if !indexed.contains(&EntityKey {
                        media_type: media_type.clone(),
                        dir: dir.clone(),
                    }) {
                        entities.insert(EntityKey {
                            media_type: media_type.clone(),
                            dir,
                        });
                    }
                }
            }
            Err(e) => log::error!(
                "select({}) failed for {media_type}: {e}",
                scan_dir.display()
            ),
        }
    }
}

fn handle_known_root(
    vm: &MediaVm,
    media_type: &str,
    known: &Path,
    entities: &mut BTreeSet<EntityKey>,
    vanished: &mut HashSet<PathBuf>,
) {
    if !known.exists() {
        vanished.insert(known.to_path_buf());
        return;
    }

    match select_roots(vm, media_type, known) {
        Ok(roots) if roots.iter().any(|root| root == known) => {
            entities.insert(EntityKey {
                media_type: media_type.to_string(),
                dir: known.to_path_buf(),
            });
        }
        Ok(roots) => {
            // The marker vanished (or moved): the directory is no longer a root.
            vanished.insert(known.to_path_buf());
            for dir in roots {
                entities.insert(EntityKey {
                    media_type: media_type.to_string(),
                    dir,
                });
            }
        }
        Err(e) => log::error!("select({}) failed for {media_type}: {e}", known.display()),
    }
}

fn known_root_ancestor(
    indexed: &BTreeSet<EntityKey>,
    media_type: &str,
    path: &Path,
) -> Option<PathBuf> {
    let mut current = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };

    loop {
        let key = EntityKey {
            media_type: media_type.to_string(),
            dir: current.clone(),
        };
        if indexed.contains(&key) {
            return Some(current);
        }
        current = current.parent()?.to_path_buf();
    }
}

fn select_roots(vm: &MediaVm, media_type: &str, dir: &Path) -> Result<Vec<PathBuf>> {
    let raw = vm.select_media_roots(media_type, dir)?;

    let mut roots = Vec::new();
    for entry in raw {
        if let Ok(canon) = PathBuf::from(entry).canonicalize()
            && canon.is_dir()
        {
            roots.push(canon);
        }
    }
    roots.sort();
    roots.dedup();
    Ok(roots)
}

fn nearest_existing_dir(path: &Path, init: &Path) -> PathBuf {
    let mut current = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map_or_else(|| init.to_path_buf(), Path::to_path_buf)
    };

    loop {
        if current.exists() && current.starts_with(init) {
            return current;
        }
        let Some(parent) = current.parent() else {
            return init.to_path_buf();
        };
        if !parent.starts_with(init) {
            return init.to_path_buf();
        }
        current = parent.to_path_buf();
    }
}
