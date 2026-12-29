# `datamile-fs`

Paths, file stats, atomic writes, process lock guards, and a TOML-to-JSON
conversion. The crate depends on nothing else in the workspace. It owns no
domain concept: it knows no entity and no cache.

## `FileMeta`

The lock wire format for one file: whole seconds since the Unix epoch and the
byte size.

```rust
pub struct FileMeta {
    pub mtime: u64,
    pub byte_size: u64,
}
```

```rust
pub fn file_meta(meta: &std::fs::Metadata) -> std::io::Result<FileMeta>
```

The call returns an error when the platform reports no modification time, or
when the time is before the epoch. It never returns a zero in that case,
because a zero compares equal to a real stamp.

The type is `Copy`, so a caller can pass it around without a clone.

## `FileStamp`

The change-detection format for one file: nanoseconds since the Unix epoch and
the byte size.

```rust
pub struct FileStamp {
    pub mtime_ns: u128,
    pub byte_size: u64,
}
```

```rust
pub fn file_stamp(meta: &std::fs::Metadata) -> std::io::Result<FileStamp>
```

`FileStamp` is finer than `FileMeta`. Two consumers key work on it:

- `datamile-cache` hashes it into a cache file name.
- The state files of `datamile-domain` record it to decide whether an entity is
  dirty.

A read error is an error, never a guessed zero. The value keys a cache entry, so
a default points at the wrong one.

## Atomic writes

### `write_atomic`

```rust
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()>
```

Writes `bytes` to a temp file in the same directory, then renames it onto
`path`. The rules:

- The call creates the parent directory when it is missing.
- A reader never sees a half-written file. `path` appears only once the whole
  content is on disk.
- The temp file is created with mode `0600`.
- A temp file left by an earlier crash is removed once, then written again.
- On a write error, the temp file is removed. A process that stops during a
  write can leave the temp file. The target path holds either the old bytes or
  the new bytes.

### `write_atomic_declared`

```rust
pub fn write_atomic_declared(
    path: &Path,
    bytes: impl AsRef<[u8]>,
    writes: &SelfWrites,
) -> std::io::Result<()>
```

The same write, and it also tells a filesystem watcher that the write is this
process's own. Both paths it touches, the temp file and the target, are recorded
in `writes` before either exists. A caller that writes inside a watched tree
must use this form, or the watcher treats its own output as a user edit.

## `SelfWrites`

```rust
pub struct SelfWrites(Mutex<HashSet<PathBuf>>);
```

A set of paths this process writes. A watcher drains it, so an output write
never looks like a user edit.

```rust
impl SelfWrites {
    pub fn record(&self, path: &Path);
    pub fn forget(&self, path: &Path) -> bool;
}
```

- `record` adds a path the caller is about to write.
- `forget` removes a path and says whether it was there.

The type derives `Default`. It is safe to share behind an `Arc` or to hold as a
field.

The set lock uses the shared lock guard below, so a panic while its guard is
alive stops the process.

## Process locks

```rust
pub struct LockGuard<G> { /* inner guard and lock name */ }

pub fn lock_mutex<'a, T>(
    mutex: &'a Mutex<T>,
    name: &'static str,
) -> LockGuard<MutexGuard<'a, T>>;

pub fn lock_read<'a, T>(
    lock: &'a RwLock<T>,
    name: &'static str,
) -> LockGuard<RwLockReadGuard<'a, T>>;

pub fn lock_write<'a, T>(
    lock: &'a RwLock<T>,
    name: &'static str,
) -> LockGuard<RwLockWriteGuard<'a, T>>;
```

One shared guard for every long-lived std lock in the daemon. The guard
forwards reads and writes to the inner guard and carries the lock name.

- On a panic, dropping the guard writes `Fatal lock error: the <name> lock is
  poisoned` to standard error and exits the process with status 1.
- A lock call that sees a poisoned lock writes the same report and exits with
  status 1.
- A panic in a task with no live lock guard unwinds to the Tokio task boundary
  and fails that task only.

## Path helpers

### `expand_path`

```rust
pub fn expand_path(path_str: &str) -> PathBuf
```

Expands a leading `~` to the home directory of the current user.

| Input | Result |
| --- | --- |
| `"~"` | the home directory |
| `"~/music"` | `<home>/music` |
| `"~other/music"` | unchanged |
| `"rel/path"` | unchanged |

When the platform reports no home directory, the input comes back unchanged.

### `resolve_path`

```rust
pub fn resolve_path(path_str: &str, config_dir: &Path) -> PathBuf
```

Resolves a configured path against the config directory. The steps are:

1. Expand `~`.
2. Return the path unchanged when it is absolute.
3. Return `config_dir/path` when that exists.
4. Otherwise, look one level down: return `<config_dir>/<sub>/path` for the
   first subdirectory that holds the path.
5. Otherwise return `config_dir/path`, which can be missing.

Step 4 exists for the common layout where a config directory holds one folder
per media type, and a relative storage path points inside one of them.

The call never fails. It returns the best path it found, so the caller decides
what a missing path means.

## TOML to JSON

```rust
pub fn toml_to_json(val: toml::Value) -> serde_json::Value
```

Converts one TOML value into the JSON tree every reader shares.

- A TOML datetime becomes a string, because JSON has no datetime.
- A non-finite float becomes `null`, because JSON has no syntax for one.
- An array and a table convert element by element, so the shape is kept.
