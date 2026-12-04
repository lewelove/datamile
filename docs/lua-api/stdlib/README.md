# The `d.*` standard library

`datamile-lua-stdlib` mounts the `d` table into any `mlua::Lua` VM. The crate
depends on no Datamile crate. It reads no configuration, knows no lock file and
owns no cache.

A host gets three separate seams and uses only the ones it needs:

1. The library itself, through `build_table` or `install`.
2. File access, through `FsHooks` and the per-entity memo.
3. An isolated script environment, through `EnvHooks`.

## Mounting the library

### `build_table(lua) -> mlua::Result<Table>`

Builds the `d` table and returns it. The function does not touch `_G`.

Use it when the host has its own namespace and binds the table itself.

```rust
let datamile = datamile_lua_stdlib::build_table(&lua)?;
lua.globals().set("d", &datamile)?;
```

### `install(lua) -> mlua::Result<Table>`

Builds the `d` table and binds it to both `_G.d` and `_G.datamile`. Both names
point to the same table.

```rust
datamile_lua_stdlib::install(&lua)?;
lua.load("return d == datamile").eval::<bool>()?; // true
```

### `serialize_options() -> SerializeOptions`

Returns the serde options the library uses. A Lua `nil` field becomes an omitted
key, not a JSON `null`.

```rust
let value = lua.to_value_with(&payload, datamile_lua_stdlib::serialize_options())?;
```

### `expand_path(raw) -> PathBuf`

Expands a leading `~` to the home directory of the current user.

| Input | Result |
| --- | --- |
| `"~"` | the home directory |
| `"~/music"` | `<home>/music` |
| `"~other/music"` | unchanged |
| `"rel/path"` | unchanged |

When the platform reports no home directory, the input comes back unchanged.

## Filesystem hooks

### `FsHooks`

A plain data struct of function pointers. It is `Copy`, so the library copies it
out of `lua.app_data` before it calls one. A hook can therefore call back into
Lua or borrow host state without a panic.

```rust
pub struct FsHooks {
    pub on_read: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
    pub allow_entry: Option<fn(&Lua, &Path) -> bool>,
    pub read_object: Option<ObjectReader>,
}
```

| Field | When it runs | Contract |
| --- | --- | --- |
| `on_read` | before every file read and before the memo lookup | The path is canonical: absolute, with symlinks resolved. A host can refuse it or record it as a dependency. |
| `allow_entry` | for every walked directory entry | `false` hides the entry. A hidden directory hides its whole subtree. |
| `read_object` | for `d.fs.read_json` and `d.fs.read_toml` when the file exists | The host parses the object and returns it as `serde_json::Value`. |

### `set_fs_hooks(lua, hooks)`

Attaches the hooks to one VM. A later call replaces the earlier hooks. The plain
`d` table works without hooks.

```rust
datamile_lua_stdlib::set_fs_hooks(&lua, FsHooks {
    on_read: Some(record_dependency),
    allow_entry: Some(hide_lock_files),
    read_object: Some(read_object_cached),
});
```

### The `read_object` contract

`read_object` receives the VM, an `ObjectFormat` (`ObjectFormat::Json` or
`ObjectFormat::Toml`), the path the script named, and its canonical form. The
host reads its own cache root from `lua.app_data`, because the library has no
cache root.

The hook returns a JSON tree. An empty JSON object becomes a table with the
`empty_dict` marker, so `{}` survives a decode and an encode.

### The missing-file dependency invariant

Every reader runs `on_read` before it touches the disk. A missing file still
reaches the hook. The hook must record a dependency only when
`path.is_file()` is true. The library never records a dependency on its own, so
a missing file can never keep a stale entity alive.

## Per-entity memo

This seam is the memo. It keeps one Lua value per reader kind and canonical
path for the life of one entity.

### `enable_memo(lua)`

Starts an empty memo on the VM. A reader then computes each `(kind, path)` pair
at most once until `clear_memo` runs.

### `clear_memo(lua)`

Drops every memoized reader result. Call it between entities.

### `read_memoized(lua, kind, path, compute) -> mlua::Result<Value>`

Reads one file through the memo and the hooks. The steps are:

1. Expand `~`.
2. Canonicalize the path.
3. Run `FsHooks::on_read`.
4. Look in the memo.
5. Run `compute` with the canonical path.
6. Store the converted value.

`on_read` runs before the memo lookup. A compile guard therefore refuses a
`*.lock.json` path even when its value is already in hand.

`kind` separates readers that parse the same file in different ways, such as
`"json"`, `"toml"` or `"audio"`.

```rust
let value = datamile_lua_stdlib::read_memoized(&lua, "audio", &path, |canon| {
    Ok::<_, anyhow::Error>(probe_audio(canon)?)
})?;
```

Without `enable_memo`, `read_memoized` computes on every call. The hooks still
run.

## Isolated script environment

This seam is the isolated environment. It keeps the globals of one entity away
from the next entity and from the real `_G`.

### `EnvHooks`

```rust
pub struct EnvHooks {
    pub on_load: Option<fn(&Lua, &Path) -> mlua::Result<()>>,
}
```

`on_load` runs for every script the environment loads, with its canonical path.

### `install_isolated_env(lua, hooks) -> mlua::Result<()>`

Installs the private environment and patches `loadfile`, `dofile` and
`package.loaders`. Every chunk then runs in the private environment, and every
loaded script reports its path to `on_load`.

If you call it twice, the second call patches the already patched functions.
Call it once per VM.

### `exec_in_env(lua, code, name) -> mlua::Result<()>`

Runs `code` inside the environment. `name` is the chunk name that error messages
use. A value the chunk returns is dropped; register a host function when the
caller needs the value.

### `promote_env_baseline(lua) -> mlua::Result<()>`

Makes the globals that `init.lua` wrote the baseline for every later chunk.
After `init.lua` has run through `exec_in_env`, call it once.

### `reset_env_overlay(lua) -> mlua::Result<()>`

Drops every global the last entity wrote. The overlay is the layer that holds
the globals of the running entity. The swap is constant time. The call also
removes the `package.loaded` entry for every module the entity loaded, so the
next entity runs that module again.

The reset has two limits:

- It does not reach inside a table that a chunk changes in place.
- A chunk that writes with `rawset(_G, ...)` bypasses the overlay. That key
  survives the reset.

## Modules

| File | Module |
| --- | --- |
| [fn.md](fn.md) | `d.fn` |
| [fmt.md](fmt.md) | `d.fmt` |
| [get.md](get.md) | `d.get` |
| [str.md](str.md) | `d.str` |
| [list.md](list.md) | `d.list` |
| [tbl.md](tbl.md) | `d.tbl` |
| [json.md](json.md) | `d.json` |
| [toml.md](toml.md) | `d.toml` |
| [fs.md](fs.md) | `d.fs` |
| [system.md](system.md) | `d.system` |

## Conventions

A reader returns `nil` when the file is missing. `d.fs.read_lines` returns an
empty list instead. A parse error is loud.

A writer rejects a value it cannot represent. It never writes a silent default.

An option table rejects an unknown key. A typo fails the call.

A list is a table whose keys are exactly `1..#table`. A hole or a map fails a
list call.
