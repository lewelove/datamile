# Spec: Keyed Object Cache

## Problem Statement

`datamile-cache` stores cached reader results under `<cache_root>/objects/<blake3(canon_path:size:mtime)>.json`, holding one unnamed JSON value per file stat. That creates two problems:

1. **Cross-reader collisions:** Every `d.fs` reader (`read_json`, `read_toml`, `read_audio`, and future readers such as `read_image`) writes to the exact same path for a given file. Calling a second reader on a file deserializes the first reader's blob as the wrong type, deletes it, and overwrites it.
2. **Orphan cache growth:** Because `size` and `mtime` are part of the filename, every edit to a file leaves behind a dead cache file in `objects/` forever.

## Solution

Key each cache file solely by canonical path—`<cache_root>/<namespace>/<blake3(canon_path)>.json`—and store `(size, mtime)` inside the JSON envelope alongside a map keyed by the stdlib reader name:

```json
{
  "size": 1048576,
  "mtime": 1700000000000000000,
  "entries": {
    "read_image": { "...": "..." },
    "read_toml": { "...": "..." }
  }
}
```

Multiple readers on the same file share one envelope without colliding, and editing a file invalidates and updates that envelope in place.

## User Stories

1. As a user, I want `objects/` cache files named `<blake3(canon_path)>.json`, so that editing a file updates its cache entry in place instead of leaving orphan files behind.
2. As a user, I want cached values inside each file stored under the stdlib function key (`read_json`, `read_toml`, `read_audio`, `read_image`), so that multiple readers can inspect the same file without clobbering each other.
3. As a user, I want the envelope to check `(size, mtime)` before returning any entry, so that modifying a file on disk invalidates all stale reader entries for that file at once.
4. As a user, I want a cache hit for one reader on an unchanged file to leave the cache file untouched on disk, so that warm reads never perform write I/O.
5. As a user, I want a second reader hitting the same unchanged file to preserve existing entries from other readers, so that both stay warm across runs.
6. As a user, I want a missing or corrupt cache file, or an entry whose schema no longer deserializes, to drop only the invalid data and recompute cleanly, so that cache corruption never fails a compile.
7. As a user, I want failed `compute` calls to leave the disk cache unwritten, so that transient errors or non-matching file types do not pollute `objects/`.
8. As a user, I want concurrent `rayon` compile workers reading the same external file to stay free of corrupted JSON and lost reader keys.

## Implementation Decisions

### Cache path & envelope

`read_or_compute_cached` in `core/datamile-cache/src/lib.rs` gains a `key: &str` parameter:

```rust
pub fn read_or_compute_cached<T, E, F>(
    path: &Path,
    cache_root: &Path,
    namespace: &str,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>,
```

- **Path:** `canon_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf())`, hashed via `stat::calculate_path_hash(&canon_path)` into `<cache_root>/<namespace>/<hash>.json`.
- **Envelope:**
  ```rust
  struct ObjectCacheEnvelope {
      size: u64,
      mtime: u128,
      entries: BTreeMap<String, Value>,
  }
  ```
  `BTreeMap` keeps reader keys deterministically ordered on disk.

### Lookup & invalidation flow

1. Stat `path` via `FileStat::from(&fs::metadata(path)?)`. Missing paths surface `io::ErrorKind::NotFound` immediately without touching the cache.
2. Read and parse `ObjectCacheEnvelope` from `cache_file` if it exists.
3. If `envelope.size == stat.size && envelope.mtime == stat.mtime`:
   - If `envelope.entries.get(key)` exists and `serde_json::from_value::<T>` succeeds, return `Ok(cached)` immediately without writing to disk.
4. Compute `let computed = compute(path)?;` outside any cache write lock. If `compute` fails, return `Err` without modifying `cache_file`.
5. Serialize `computed` to `serde_json::Value`. Re-read `cache_file` under a lightweight striped `Mutex` (keyed by `cache_file` hash so independent files never contend, and never held across `compute`), reset `entries` if `(size, mtime)` no longer matches or parsing fails, insert `(key, val)`, and persist with `datamile_fs::write_atomic`.

Using `write_atomic` plus the short striped lock around the merge prevents concurrent `rayon` workers from seeing half-written files or losing a sibling reader's newly inserted key on shared external files.

### Reader key assignments

- `datamile_cache::read_object_cached`: keys `"read_json"` for JSON and `"read_toml"` for TOML (derived from `ObjectFormat`).
- `datamile_audio::probe_file_cached`: namespace `"objects"`, key `"read_audio"`.
- `datamile_images` source probe (`probe_image_cached`): namespace `"objects"`, key `"read_image"`.

## Testing Decisions

### Primary seam: `datamile-cache`

Drive through `read_or_compute_cached` and `read_object_cached` against temporary directories:

- Reading a file once computes and writes `<cache_root>/<namespace>/<blake3(canon_path)>.json`; reading again returns the stored value without invoking `compute` or updating the cache file's mtime.
- Modifying the file on disk updates the same `<blake3(canon_path)>.json` file in place (file count in `objects/` remains `1`, not `2`) and drops stale reader entries.
- Storing two distinct reader keys (e.g., `"read_toml"` and `"read_image"` or two test keys) on the same unchanged file preserves both entries in `entries` and returns each typed value without re-invoking the other's `compute`.
- A corrupt envelope JSON or a single entry whose schema no longer deserializes is rebuilt cleanly without erroring.
- Concurrent threads writing different keys to the same path preserve all keys.
- Empty documents, unsupported extensions, missing files, and malformed JSON/TOML keep their existing error and `null` semantics.

### Secondary seam: `datamile-audio`

- `probe_file_cached_uses_the_objects_namespace` continues verifying that a single file is created under `<cache_root>/objects/` and reused across calls, with the envelope storing its payload under `"read_audio"`.

## Out of Scope

- Cache eviction, size limits, or garbage collection of entries for deleted source files.
- Cross-process file locking on cache envelopes (`write_atomic` prevents corruption; single-writer daemon/CLI lock prevents concurrent passes).
- Keeping or reading legacy `<canon_path:size:mtime>.json` blobs.

