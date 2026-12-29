# Storage

Owns: path expansion, resolution, lexical normalization, file stamps and metadata, atomic write and self-write tracking, process lock guards, and the object cache layout and key rule.
Code homes: crates/datamile-fs, crates/datamile-cache

Shared low-level services: path expansion, resolution, and lexical
normalization, file stamps, atomic writes with self-write tracking, process
lock guards, and the on-disk object cache. Every crate that touches the
filesystem for path resolution, stamps, or cached reader results uses these
contracts.

## Process locks

`datamile-fs` owns the process lock guard for long-lived daemon std locks:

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

The guard forwards access to the inner guard and carries the lock name.

- A panic while the guard is alive writes a fatal lock report that names the
  lock and stops the process with status 1.
- A lock call that finds a poisoned lock writes the same report and stops the
  process with status 1.
- A panic in a task with no live lock guard unwinds to the task boundary and
  fails that task only.
- For example, `lock_read(&self.logic, "LogicEngine")` names `LogicEngine` in a
  fatal lock report.

## Paths

Three operations serve every caller:

- `expand_path(text)`: expands a leading `~` or `~/...` into the home
  directory. Every other string returns unchanged. With no home directory,
  the text returns unchanged.
- `normalize_path(path)`: collapses `.` and `..` segments without consulting
  the filesystem. A parent segment pops the previous segment, and a parent
  segment with no previous segment has no effect. For example,
  `/music/../music/album/./` becomes `/music/album`.
- `resolve_path(text, config_dir)`: expands `~` first. An absolute result
  is returned as is. A relative result is tried as `config_dir/<text>`; if
  that does not exist, each immediate subdirectory of `config_dir` is
  tried in natural string order of directory name as `<subdir>/<text>`,
  and the first existing match is returned. With no match, `config_dir/<text>` is returned.

A configuration value resolved with `resolve_path` therefore resolves
relative to the configuration directory, or to a sibling directory beside
it.

Path admission for compile hooks and Lock paths is owned by
`model/locations.md`.

The configuration path resolution order lives in `config/config.md`.

## File stamps

Two stamp shapes are contracts:

| Type | Fields | Rule |
| --- | --- | --- |
| `FileMeta` | `mtime: u64`, `byte_size: u64` | `mtime` is whole seconds since the Unix epoch. |
| `FileStamp` | `mtime_ns: u128`, `byte_size: u64` | `mtime_ns` is nanoseconds since the Unix epoch. |

A missing modification time or a time before the Unix epoch is an error.
A stamp is never zero-filled for an error.

`FileStamp` is the identity of a file for the object cache. `FileMeta` is
stored in Lock image source entries. The index root state uses the
nanosecond stamp.

## Atomic write

A write replaces a file so a reader sees either the old bytes or the new
bytes, never a partial file:

- The write targets the path's parent directory. A path with no parent
  fails with an invalid-input error.
- Missing parent directories are created.
- A temp file is created in the same directory with `create_new` and
  owner-only permissions. Its name is `.datamile-tmp-<pid>-<counter>`.
  If the chosen temp name already exists, the old file is removed and the
  same name is created once more.
- All bytes are written, then the temp file renames over the target.
- On a write error, the temp file is removed. A process that stops during a
  write can leave the temp file. The target path holds either the old bytes or
  the new bytes.

`write_atomic_declared` takes a self-write set. It records the temp path
and the target path before creating either file, and forgets them when the
write fails or the temp is removed.

### Self-writes

A self-write set is a process-local set of paths behind a lock. The
watcher ignores every path under the configured `storage.cache` root by
path ownership. The daemon records every write outside that root in the
self-write set. Each such write uses `write_atomic_declared`, which records
the temp path and the target path before creating either file and forgets
them when the write fails or the temp is removed. The watcher drops paths
found in the set before classifying a filesystem event.

## Object cache

Readers that parse a file once per file content store their result under
the cache root:

```
<cache_root>/objects/<digest>.json
```

The digest is the lowercase hex blake3 hash of:

```
<reader key bytes> || 0x00 || byte_size (u64, little-endian)
    || mtime_ns (u128, little-endian) || <canonical path bytes>
```

Reader keys: `read_json`, `read_toml`, and `read_image`. Distinct keys,
paths, sizes, or mtimes produce distinct files. Entries from older stamps
are not removed.

The cached compute contract:

1. Canonicalize the path. A missing path is a missing file, so step 2 fails
   the read. Any other canonicalization failure fails the read with the path
   and OS error and writes no cache entry. For example, a broken symlink fails
   the read and never shares a cache entry with another path.
2. Stat the path for its `FileStamp`. A missing file fails the read.
3. If the cache file exists and holds the value, return the cached value.
4. Otherwise compute the value. A compute error returns the error and
   writes no cache file.
5. Serialize the value as JSON and write the cache file atomically. A
   serialize failure or cache write failure logs a warning with the cache
   path and error, and the computed value still returns.

A cache file that does not parse is treated as a miss and is removed. A
failed removal logs a warning with the cache path and error, and the read
still misses. A cache read failure is a miss.

### Object documents

The object reader returns a JSON value for a JSON, TOML, or other
document:

- The format comes from the path extension, or is passed explicitly by
  the caller. The explicit format wins.
- Empty or whitespace-only text reads as JSON `null`.
- A JSON parse failure reports the path and the parser message. A TOML
  parse failure reports the path and the parser message after converting
  TOML to JSON.
- An unsupported extension reports the path and the expected extensions
  `json` and `toml`.

TOML conversion to JSON: a TOML datetime becomes a string; arrays and
tables convert recursively.

### Probe results

An image source probe stores `{ width, height, format, mtime, byte_size,
raw_hash }` under the `read_image` key with the same digest rule. `raw_hash`
is the blake3 hash of the source bytes and feeds the Image address rule in
`library/images.md`. A source that is not an image fails the probe and stores
nothing. The probe result shares the cache layout with object documents and is
invalidated by the same stamp rule.

## Error identifiers

| Error | Message shape |
| --- | --- |
| Invalid extension | `Invalid file extension: Expected '<expected>' in <path>` |
| IO | `IO Error: <os error>` |
| Canonicalize | `IO Error: <os error>` naming the failed path |
| JSON parse | `Parse Error: Failed to parse JSON in <path>: <parser message>` |
| TOML parse | `Parse Error: Failed to parse TOML in <path>: <parser message>` |
| JSON serialize | `Serialization Error: <serializer message>` |

The read-only and write error mapping of Locks is in `model/lock.md`.

## Boundaries

- `model/lock.md` owns Lock fields that carry `FileMeta` values and the
  Lock write outcome.
- `library/compile.md` owns the state file layout and the dirty rule that
  compares `FileStamp` values.
- `library/images.md` owns image master and derivative paths under the
  cache root.
- `config/config.md` owns the `storage.cache` key and its default
  expansion.
- `config/stdlib.md` owns the `d.fs` functions that call these services.
- `wire/system.md` owns the server shutdown rule that a fatal lock panic
  triggers.
