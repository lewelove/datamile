# `datamile-stdlib`

The `d.*` Lua standard library, built for any `mlua::Lua` host. The crate
depends on nothing else in the workspace. It never reads a config path, never
parses a lock, and never owns a cache.

The Lua side of this crate is documented in `../stdlib/`. This page documents
the Rust API and the four host seams.

## Seams

A host gets four independent seams and uses only the ones it needs:

1. The library itself, through `build_table` or `install`.
2. File access, through `FsHooks` and the per-entity memo.
3. An isolated script environment, through `EnvHooks`.
4. The execution working directory, through `set_working_dir` and
   `working_dir`.

Every hook is a plain `fn` pointer, so a hook struct is `Copy`. The crate copies
the struct out of `lua.app_data` before it calls one. A hook can therefore call
back into Lua or borrow host state without a panic.

A `Lua` value is not `Send`. One VM belongs to one thread, and every call here
runs on that thread.

## Mounting the library

```rust
pub fn build_table(lua: &Lua) -> mlua::Result<Table>;
pub fn install(lua: &Lua) -> mlua::Result<Table>;
```

- `build_table` builds the `d` table and returns it. It does not touch `_G`.
- `install` builds the table and binds it to both `_G.d` and `_G.datamile`. The
  two names point to one table.

```rust
pub fn serialize_options() -> mlua::serde::SerializeOptions;
pub fn expand_path(raw: &str) -> PathBuf;
```

- `serialize_options` keeps `nil` and `unit` out of serialized output. A Lua
  `nil` field becomes an omitted key, not a JSON `null`, which is what every
  reader in the library expects.
- `expand_path` expands a leading `~` or `~/...` to the home directory of the
  current user, so `~` becomes `<home>` and `~/music` becomes `<home>/music`.
  `~user` and every other input come back unchanged. A missing home directory
  leaves the input untouched.

The crate keeps its own copy of `expand_path` on purpose. It must not depend on
`datamile-fs`.

## The filesystem seam

```rust
pub enum ObjectFormat {
    Json,
    Toml,
}

pub type ObjectReader =
    fn(&Lua, ObjectFormat, &Path) -> mlua::Result<serde_json::Value>;

pub struct FsHooks {
    pub on_read: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
    pub allow_entry: Option<fn(&Lua, &Path) -> bool>,
    pub read_object: Option<ObjectReader>,
}
```

| Field | When it runs | Contract |
| --- | --- | --- |
| `on_read` | before every read and before the memo lookup | The path is resolved absolute. An existing path is canonical with symlinks resolved; a missing path holds its canonical existing prefix plus the missing suffix. A host can refuse it or record it as a dependency. |
| `allow_entry` | for every walked directory entry | `false` hides the entry. A hidden directory hides its whole subtree. |
| `read_object` | for `d.fs.read_json` and `d.fs.read_toml` when the file exists | The host parses the object and returns it as a `serde_json::Value`. |

```rust
pub fn set_fs_hooks(lua: &Lua, hooks: FsHooks);
```

Attaches the hooks to one VM. A later call replaces the earlier set. The plain
`d` table works without hooks.

### The `read_object` contract

`read_object` receives the VM, an `ObjectFormat`, and the resolved absolute
path. The host reads its own cache root from `lua.app_data`, because the
library has no cache root.

The hook returns a JSON tree. An empty JSON object becomes a table with the
`empty_dict` marker, so `{}` survives a decode and an encode.

### The missing-file rule

Every reader runs `on_read` before it touches the disk. A missing file still
reaches the hook. The hook must record a dependency only when
`path.is_file()` is true. The library never records a dependency on its own, so
a missing file never keeps an entity out of the next compile.

### The memo

```rust
pub fn enable_memo(lua: &Lua);
pub fn clear_memo(lua: &Lua);
```

- `enable_memo` starts an empty memo on the VM. A reader then computes each
  `(kind, path)` pair at most once until `clear_memo` runs.
- `clear_memo` drops every memoized result. Call it between entities.

```rust
pub fn read_memoized<T, F>(
    lua: &Lua,
    kind: &str,
    path: &Path,
    compute: F,
) -> mlua::Result<mlua::Value>
where
    T: Serialize,
    F: FnOnce(&Path) -> anyhow::Result<T>;
```

Reads one file through the memo and the hooks. The steps are:

1. Resolve the path through the execution working directory rule.
2. Run `FsHooks::on_read` with the resolved absolute path.
3. Look in the memo.
4. Run `compute` with the resolved absolute path.
5. Store the converted value for an existing file. A missing file is never
   stored in the memo.

`on_read` runs before the memo lookup on purpose: a compile guard must refuse a
`*.lock.json` path even when its value is already in hand.

`kind` separates readers that parse the same file in different ways, such as
`"read_json"`, `"read_toml"`, `"read_image"`, or `"read_audio"`.

Without `enable_memo`, the call computes on every call. The hooks still run.

## The execution working directory seam

```rust
pub fn working_dir(lua: &Lua) -> mlua::Result<PathBuf>;
pub fn set_working_dir(lua: &Lua, dir: &Path) -> mlua::Result<()>;
```

- `working_dir` returns the VM execution working directory. A new VM uses the
  host process working directory.
- `set_working_dir` sets it. `dir` must be an absolute canonical path. A caller
  saves the previous value and restores it after a nested scope.
- Relative `d.fs` paths and the default `d.system` child directory resolve
  against this directory. The domain sets it to the configuration directory,
  Init directory, Entity dir, or CLI process directory for each scope.

## The isolated environment seam

```rust
pub struct EnvHooks {
    pub on_load: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
}

pub fn install_isolated_env(lua: &Lua, hooks: EnvHooks) -> mlua::Result<()>;
pub fn exec_in_env(lua: &Lua, code: &str, name: &str) -> mlua::Result<()>;
pub fn promote_env_baseline(lua: &Lua) -> mlua::Result<()>;
pub fn reset_env_overlay(lua: &Lua) -> mlua::Result<()>;
```

`on_load` runs for every script the environment loads, with its canonical path.

`install_isolated_env` installs the private environment and patches `loadfile`,
`dofile`, and `package.loaders`. Every chunk then runs in the private
environment, and every loaded script reports its path to `on_load`.

Call it once per VM. A second call patches the already patched functions.

`exec_in_env` runs `code` inside the environment. `name` is the chunk name the
error messages use. A value the chunk returns is dropped. A caller that needs a
value registers a host function that captures it. The call fails when
`install_isolated_env` has not run on this VM.

`promote_env_baseline` makes the globals `init.lua` wrote the baseline every
later chunk reads. Call it once, after `init.lua` has run through
`exec_in_env`.

`reset_env_overlay` drops every global the previous entity's scripts wrote.

- The swap is constant time. It is not a walk of `_G`.
- It covers new keys, overwritten values, and deleted keys at the top level.
- It removes the `package.loaded` entry of every module the entity loaded, so
  the next entity runs that module again.

The reset has two limits:

- It does not reach inside a table a chunk changes in place.
- A chunk that writes with `rawset(_G, ...)` bypasses the overlay, so that key
  survives the reset.

### Environment shape

A chunk reads through two layers. The config layer holds what `init.lua` wrote.
The current layer holds what the running entity wrote.

- A read checks the current layer, then the config layer, then the real `_G`.
- `_G` names the environment itself, never the real globals table.
- An assignment to `_G` is dropped, so a chunk cannot replace the environment
  for every later entity.
- A deleted key gets its own record, so `FOO = nil` does not fall through to the
  config value.
