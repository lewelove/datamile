//! The `d.*` Lua standard library, built for any `mlua::Lua` host.
//!
//! The crate knows nothing about Datamile: it never reads a config path, never
//! parses a lock file and never owns a cache. A host gets three independent
//! seams and uses only the ones it needs.
//!
//! 1. [`build_table`] / [`install`] add the `d` table to a bare VM.
//! 2. [`set_fs_hooks`] plus [`read_memoized`] let a host intercept file reads,
//!    filter directory walks and memoize parsed objects per entity.
//! 3. [`install_isolated_env`] gives user scripts a private environment, so a
//!    config global and a per-entity global never meet.

#[cfg(test)]
mod tests;

mod functions;
mod helpers;
mod serde_lua;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Result as AnyResult;
use mlua::serde::SerializeOptions;
use mlua::{Lua, LuaSerdeExt, Table};
use serde::Serialize;

/// Lua plumbing installed by [`install_isolated_env`].
///
/// The chunk returns a control table: the environment every config chunk runs
/// in, plus the two functions that promote and reset its layers. Nothing in it
/// touches `_G` except the `loadfile`/`dofile`/`package.loaders` patches the
/// spec requires.
const RUNTIME_LUA: &str = include_str!("runtime.lua");

/// Registry slot holding the control table `runtime.lua` returns.
const ENV_CONTROL_KEY: &str = "datamile.stdlib.env";

/// File format a host object reader must parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFormat {
    Json,
    Toml,
}

/// Signature of [`FsHooks::read_object`].
pub type ObjectReader =
    fn(&Lua, ObjectFormat, &Path, &Path) -> mlua::Result<serde_json::Value>;

/// Host callbacks the stdlib runs around its own file access.
///
/// Every hook is a plain `fn` pointer, so the struct is [`Copy`]. The stdlib
/// copies it out of `lua.app_data` before calling one, which is why a hook may
/// re-enter the VM or borrow host state without a panic.
#[derive(Clone, Copy, Default)]
pub struct FsHooks {
    /// Runs before a read and before a memo lookup, so a host can refuse the
    /// path (a compile guard) and record it as a dependency.
    pub on_read: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
    /// Decides whether a directory entry is visible to `d.fs.files`/`dirs`.
    pub allow_entry: Option<fn(&Lua, &Path) -> bool>,
    /// Parses a JSON or TOML object through the host cache instead of disk.
    ///
    /// Arguments are the path the script named and its canonical form. The
    /// host reads its own cache root from `lua.app_data`; the stdlib has none.
    pub read_object: Option<ObjectReader>,
}

/// Host callbacks for the isolated script environment.
#[derive(Clone, Copy, Default)]
pub struct EnvHooks {
    /// Runs for every script the environment loads, with its canonical path.
    pub on_load: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
}

/// One memoized reader result, keyed by reader kind and canonical file path.
#[derive(PartialEq, Eq, Hash)]
struct MemoKey {
    kind: String,
    path: PathBuf,
}

/// Per-entity reader cache, installed by [`enable_memo`].
#[derive(Default)]
struct Memo {
    entries: HashMap<MemoKey, mlua::Value>,
}

impl MemoKey {
    fn new(kind: &str, path: &Path) -> Self {
        Self {
            kind: kind.to_string(),
            path: path.to_path_buf(),
        }
    }
}

impl Memo {
    fn value(&self, kind: &str, path: &Path) -> Option<mlua::Value> {
        self.entries.get(&MemoKey::new(kind, path)).cloned()
    }

    fn store(&mut self, kind: &str, path: &Path, value: mlua::Value) {
        self.entries.insert(MemoKey::new(kind, path), value);
    }
}

/// Builds the `d` table without touching `_G`.
///
/// A host that already has its own global namespace calls this and binds the
/// result wherever it wants.
pub fn build_table(lua: &Lua) -> mlua::Result<Table> {
    let datamile = lua.create_table()?;

    functions::register_all(lua, &datamile)?;

    Ok(datamile)
}

/// Builds the `d` table and binds it to both `_G.d` and `_G.datamile`.
///
/// The two globals name the same table, so a script may use either alias.
pub fn install(lua: &Lua) -> mlua::Result<Table> {
    let datamile = build_table(lua)?;
    let globals = lua.globals();

    globals.set("d", &datamile)?;
    globals.set("datamile", &datamile)?;

    Ok(datamile)
}

/// Options that keep `nil` and `unit` out of serialized output.
///
/// A Lua `nil` field becomes an omitted key, not a JSON `null`, which is what
/// every reader in the library expects.
#[must_use]
pub const fn serialize_options() -> SerializeOptions {
    SerializeOptions::new()
        .serialize_none_to_null(false)
        .serialize_unit_to_null(false)
}

/// Expands a leading `~` to the current user's home directory.
///
/// `"~"` becomes the home directory, `"~/music"` becomes `<home>/music`, and
/// every other input is returned unchanged. A missing home directory leaves the
/// input untouched.
///
/// The few lines are a deliberate copy, not an oversight: this crate must not
/// depend on `datamile-fs`, so the helper stays private and self-contained.
#[must_use]
pub fn expand_path(raw: &str) -> PathBuf {
    expand_path_buf(Path::new(raw))
}

/// [`expand_path`] for callers that already hold a typed path.
fn expand_path_buf(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }

    path.to_path_buf()
}

/// Canonical form of `path`, or `path` itself when it does not exist yet.
pub(crate) fn canonical_path(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return canon;
    }

    path.to_path_buf()
}

/// Attaches filesystem hooks to this VM.
///
/// Installing hooks replaces any earlier set. The hooks are only consulted by
/// readers and walkers; the plain `d` table works without them.
pub fn set_fs_hooks(lua: &Lua, hooks: FsHooks) {
    lua.set_app_data(hooks);
}

/// Copies the installed hook struct of type `T`, so no `app_data` borrow is
/// held while a hook runs.
pub(crate) fn copy_hooks<T: Copy + Default + 'static>(lua: &Lua) -> T {
    if let Some(hooks) = lua.app_data_ref::<T>() {
        return *hooks;
    }

    T::default()
}

/// Runs `FsHooks::on_read` for an already canonical path.
///
/// The hook runs with no `app_data` borrow held: `copy_hooks` returns a copy.
pub(crate) fn notify_read(lua: &Lua, canon_path: &Path) -> mlua::Result<()> {
    let Some(on_read) = copy_hooks::<FsHooks>(lua).on_read else {
        return Ok(());
    };

    on_read(lua, canon_path)
}

/// Starts an empty per-entity memo.
///
/// Call it once per VM. Readers then compute each `(kind, path)` pair at most
/// once until [`clear_memo`] runs.
pub fn enable_memo(lua: &Lua) {
    lua.set_app_data(Memo::default());
}

/// Drops every memoized reader result, so the next entity reads fresh files.
pub fn clear_memo(lua: &Lua) {
    let Some(mut memo) = lua.app_data_mut::<Memo>() else {
        return;
    };

    memo.entries.clear();
}

/// Returns the memoized Lua value for `(kind, canon_path)`, if the memo holds
/// one.
fn memo_value(lua: &Lua, kind: &str, canon_path: &Path) -> Option<mlua::Value> {
    let memo = lua.app_data_ref::<Memo>()?;

    memo.value(kind, canon_path)
}

/// Stores a Lua value in the memo when one is enabled.
fn memo_store(lua: &Lua, kind: &str, canon_path: &Path, value: mlua::Value) {
    let Some(mut memo) = lua.app_data_mut::<Memo>() else {
        return;
    };

    memo.store(kind, canon_path, value);
}

/// Reads a file through the memo and the filesystem hooks.
///
/// The pipeline is: expand `~`, canonicalize, run [`FsHooks::on_read`], look in
/// the memo, run `compute`, store the converted value. `compute` receives the
/// canonical path, so a cache lookup inside it needs no second syscall.
///
/// `on_read` runs before the memo lookup on purpose: a compile guard must
/// refuse a `*.lock.json` path even when its value is already in hand.
pub fn read_memoized<T, F>(
    lua: &Lua,
    kind: &str,
    path: &Path,
    compute: F,
) -> mlua::Result<mlua::Value>
where
    T: Serialize,
    F: FnOnce(&Path) -> AnyResult<T>,
{
    read_memoized_with(lua, kind, path, compute, |lua, computed| {
        lua.to_value_with(computed, serialize_options())
    })
}

/// [`read_memoized`] with a caller-supplied Lua conversion.
///
/// The `d.fs` readers use it to keep an empty object a map, which a plain serde
/// conversion cannot do. The pipeline and the memo stay the same.
pub(crate) fn read_memoized_with<T, F, C>(
    lua: &Lua,
    kind: &str,
    path: &Path,
    compute: F,
    convert: C,
) -> mlua::Result<mlua::Value>
where
    F: FnOnce(&Path) -> AnyResult<T>,
    C: FnOnce(&Lua, &T) -> mlua::Result<mlua::Value>,
{
    let expanded = expand_path_buf(path);
    let canon_path = canonical_path(&expanded);

    notify_read(lua, &canon_path)?;

    if let Some(value) = memo_value(lua, kind, &canon_path) {
        return Ok(value);
    }

    let computed = compute(&canon_path).map_err(mlua::Error::external)?;
    let value = convert(lua, &computed)?;

    memo_store(lua, kind, &canon_path, value.clone());

    Ok(value)
}

/// Installs the isolated script environment and its load hooks.
///
/// After this call, `require`, `dofile` and `loadfile` run every chunk in the
/// private environment and report its canonical path to
/// [`EnvHooks::on_load`]. `_G` stays untouched except for those three patches.
pub fn install_isolated_env(lua: &Lua, hooks: EnvHooks) -> mlua::Result<()> {
    lua.set_app_data(hooks);

    let record_load = lua.create_function(|lua: &Lua, raw: Option<String>| {
        let Some(raw) = raw else {
            return Ok(());
        };

        notify_load(lua, &raw)
    })?;

    let control: Table = lua.load(RUNTIME_LUA).call(record_load)?;

    lua.set_named_registry_value(ENV_CONTROL_KEY, control)
}

/// Runs `EnvHooks::on_load` for the script `raw` names.
fn notify_load(lua: &Lua, raw: &str) -> mlua::Result<()> {
    let Some(on_load) = copy_hooks::<EnvHooks>(lua).on_load else {
        return Ok(());
    };

    let canon_path = canonical_path(&expand_path_buf(Path::new(raw)));

    on_load(lua, &canon_path)
}

/// Returns the control table [`install_isolated_env`] stored.
fn env_control(lua: &Lua) -> mlua::Result<Table> {
    let control: Option<Table> = lua.named_registry_value(ENV_CONTROL_KEY)?;

    control.ok_or_else(|| {
        mlua::Error::RuntimeError(String::from(
            "install_isolated_env has not run on this VM",
        ))
    })
}

/// Runs `code` inside the isolated environment.
///
/// `name` is the chunk name the error messages use. Nothing the chunk writes
/// reaches `_G`, and nothing another entity wrote is visible. A caller that
/// needs a value registers a host function that captures it.
pub fn exec_in_env(lua: &Lua, code: &str, name: &str) -> mlua::Result<()> {
    let env: Table = env_control(lua)?.get("env")?;

    lua.load(code).set_name(name).set_environment(env).exec()
}

/// Makes the globals the config wrote the baseline every later chunk reads.
///
/// A chunk still reads them, but nothing it writes lands there. Call it once,
/// after `init.lua` has run through [`exec_in_env`].
pub fn promote_env_baseline(lua: &Lua) -> mlua::Result<()> {
    call_env_control(lua, "promote")
}

/// Drops every global the previous entity's scripts wrote.
///
/// This is a constant-time swap of the overlay table, not a walk of `_G`. It
/// covers every plain assignment a script makes: new keys, overwritten values
/// and deleted ones at the top level. It has two limits. It does not reach
/// inside a config table a script mutates in place. And a script that writes
/// with `rawset(_G, ...)` bypasses the overlay, so that key survives the reset.
pub fn reset_env_overlay(lua: &Lua) -> mlua::Result<()> {
    call_env_control(lua, "reset")
}

/// Calls one function of the control table `runtime.lua` returned.
fn call_env_control(lua: &Lua, name: &str) -> mlua::Result<()> {
    let control = env_control(lua)?;
    let func: mlua::Function = control.get(name)?;

    func.call(())
}
