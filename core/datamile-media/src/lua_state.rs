//! The host state and hooks that connect the stdlib to Datamile.
//!
//! The stdlib knows nothing about locks, caches or config paths. This module
//! owns that knowledge and gives it to the stdlib through the three host seams:
//! `FsHooks`, `EnvHooks` and the per-entity memo.
//!
//! [`EngineState`] holds the one cache root, the dependencies recorded since
//! the last entity and the compile depth. It lives in `lua.app_data`, so a hook
//! reads it from the VM it already has.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::Result;
use datamile_lua_stdlib::{EnvHooks, FsHooks, ObjectFormat};
use mlua::Lua;

/// Per-VM state: the cache root, every script read or loaded, and the compile
/// depth that drives the lock-file guard.
///
/// Every field is plain data. Keep a borrow of this struct to one short block.
/// Never hold it across a file read, a cache lookup or a Lua call: a second
/// mutable borrow panics.
pub(crate) struct EngineState {
    cache_root: PathBuf,
    captured_deps: HashSet<PathBuf>,
    compile_depth: Arc<AtomicU32>,
}

impl EngineState {
    #[must_use]
    pub(crate) fn new(cache_root: PathBuf) -> Self {
        Self {
            cache_root,
            captured_deps: HashSet::new(),
            compile_depth: Arc::new(AtomicU32::new(0)),
        }
    }

    /// Starts a compile scope. Every guard counts, so nested compiles stay
    /// guarded until the outermost one ends.
    #[must_use]
    pub(crate) fn compile_guard(&self) -> CompileGuard {
        self.compile_depth.fetch_add(1, Ordering::Acquire);

        CompileGuard {
            depth: Arc::clone(&self.compile_depth),
        }
    }

    /// Whether a compile is running, in which case a lock file is an output and
    /// must stay out of every read and every directory walk.
    #[must_use]
    pub(crate) fn is_compiling(&self) -> bool {
        self.compile_depth.load(Ordering::Acquire) > 0
    }

    /// The cache root the object readers use.
    #[must_use]
    pub(crate) fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    pub(crate) fn set_cache_root(&mut self, cache_root: PathBuf) {
        self.cache_root = cache_root;
    }

    /// Records an already canonical `path` as a hot-reload dependency.
    ///
    /// During a compile a `*.lock.json` path is an error instead: a lock is
    /// always an output, so reading one must never feed the next lock.
    ///
    /// The caller canonicalizes first, so this method does no path walking. The
    /// one `is_file` check below cannot re-enter the VM, so it may stay inside
    /// the caller's borrow.
    pub(crate) fn record_dependency_canonical(
        &mut self,
        canon_path: &Path,
    ) -> mlua::Result<()> {
        if self.is_compiling() && datamile_lock::is_lock_file(canon_path) {
            return Err(mlua::Error::external(anyhow::anyhow!(
                "compile cannot read lock file '{}'; a lock is never an input",
                canon_path.display()
            )));
        }

        if canon_path.is_file() {
            self.captured_deps.insert(canon_path.to_path_buf());
        }

        Ok(())
    }

    pub(crate) fn take_dependencies(&mut self) -> HashSet<PathBuf> {
        std::mem::take(&mut self.captured_deps)
    }

    /// Drops every recorded dependency without returning it.
    pub(crate) fn clear_dependencies(&mut self) {
        self.captured_deps.clear();
    }
}

/// Marks the VM as compiling for as long as it is alive.
///
/// While any guard lives, every `d.fs` reader refuses a `*.lock.json` path and
/// the directory walkers hide lock files. Being an RAII value means a compile
/// that returns early with `?` still reopens the VM.
pub(crate) struct CompileGuard {
    depth: Arc<AtomicU32>,
}

impl Drop for CompileGuard {
    fn drop(&mut self) {
        self.depth.fetch_sub(1, Ordering::Release);
    }
}

/// Borrows the per-VM state to change it.
///
/// `MediaVm` installs one state when it builds the VM, so a missing one is a
/// bug, not a state a hook can reach.
fn state_mut(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, EngineState>> {
    lua.app_data_mut::<EngineState>().ok_or_else(missing_state)
}

/// The engine state of a VM this crate built.
///
/// [`state_mut`] returns an error because a hook runs inside Lua and must not
/// panic. A `MediaVm` always installs its state in `with_cache_root`, so the
/// methods on the VM itself use this one and treat a missing state as the
/// broken invariant it is.
pub(crate) fn installed_state_mut(lua: &Lua) -> mlua::AppDataRefMut<'_, EngineState> {
    lua.app_data_mut::<EngineState>()
        .expect("MediaVm always installs an EngineState")
}

fn missing_state() -> mlua::Error {
    mlua::Error::external(anyhow::anyhow!("EngineState is not initialized"))
}

/// Records an already canonical `path` as a hot-reload dependency of `lua`'s
/// VM.
///
/// The borrow is taken and dropped inside this function, so no caller can hold
/// it across a file read or a Lua call.
pub(crate) fn record_dependency(lua: &Lua, canon_path: &Path) -> mlua::Result<()> {
    let mut state = state_mut(lua)?;

    state.record_dependency_canonical(canon_path)
}

/// Copies the cache root, so the caller can read files and call Lua with no
/// borrow of the state held.
pub(crate) fn engine_cache_root(lua: &Lua) -> mlua::Result<PathBuf> {
    let Some(state) = lua.app_data_ref::<EngineState>() else {
        return Err(missing_state());
    };

    Ok(state.cache_root().to_path_buf())
}

/// Installs the Datamile hooks into one VM.
///
/// Call it once per VM, after [`datamile_lua_stdlib::install`]. A second call
/// would patch the already patched `loadfile`/`dofile`/`package.loaders`.
pub(crate) fn install_hooks(lua: &Lua) -> Result<()> {
    datamile_lua_stdlib::set_fs_hooks(
        lua,
        FsHooks {
            on_read: Some(record_dependency),
            allow_entry: Some(allow_entry),
            read_object: Some(read_object_cached),
        },
    );
    datamile_lua_stdlib::install_isolated_env(
        lua,
        EnvHooks {
            on_load: Some(record_dependency),
        },
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    Ok(())
}

/// `FsHooks::allow_entry`: hides lock files from every walk while a compile is
/// running.
fn allow_entry(lua: &Lua, path: &Path) -> bool {
    let Some(state) = lua.app_data_ref::<EngineState>() else {
        return true;
    };

    !state.is_compiling() || !datamile_lock::is_lock_file(path)
}

/// `FsHooks::read_object`: parses a JSON or TOML object through the disk cache.
///
/// The host owns the cache root; the stdlib has none. `named` is the path the
/// script wrote and it decides the format, while `canon` keys the cache.
fn read_object_cached(
    lua: &Lua,
    format: ObjectFormat,
    named: &Path,
    canon: &Path,
) -> mlua::Result<serde_json::Value> {
    let cache_root = engine_cache_root(lua)?;
    let format = match format {
        ObjectFormat::Json => datamile_cache::ObjectFormat::Json,
        ObjectFormat::Toml => datamile_cache::ObjectFormat::Toml,
    };

    datamile_cache::read_object_cached_canonical_with_format(
        named,
        canon,
        &cache_root,
        format,
    )
    .map_err(mlua::Error::external)
}
