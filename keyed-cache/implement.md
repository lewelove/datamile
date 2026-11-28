# Implementation Blueprint: Keyed Object Cache

## Prerequisites

- None. Standalone change across `datamile-cache` and its three workspace callers (`datamile-lua` via `read_object_cached`, `datamile-audio`, `datamile-images`).
- Existing `<cache_root>/objects/` contents on disk are discarded manually; no legacy `<canon_path:size:mtime>.json` migration or cleanup code is included.

## Cache Path & On-Disk Envelope

**File:** `core/datamile-cache/src/lib.rs`

1. **Path derivation (`disk_cache_file`):**
   - Canonicalize target path: `let canon_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());`
   - Reuse `crate::stat::calculate_path_hash(&canon_path)` (`blake3` hex over OS string bytes).
   - Output path: `cache_root.join(namespace).join(format!("{hash}.json"))`.
2. **JSON envelope:**
   ```rust
   #[derive(Serialize, Deserialize)]
   struct ObjectCacheEnvelope {
       size: u64,
       mtime: u128,
       entries: BTreeMap<String, Value>,
   }
   ```
   `BTreeMap<String, Value>` keeps reader keys sorted deterministically on disk.

## Public API Changes

### `core/datamile-cache/src/lib.rs`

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

#### Lookup & Write Flow

Keep helpers small to stay within `cognitive_complexity <= 15`:

1. `let stat = FileStat::from(&fs::metadata(path)?);` (missing paths fail immediately with `io::ErrorKind::NotFound`).
2. `let cache_file = disk_cache_file(path, cache_root, namespace);`
3. `try_read_cached_entry::<T>(&cache_file, stat, key)`:
   - Read and deserialize `ObjectCacheEnvelope`.
   - If `envelope.size == stat.size && envelope.mtime == stat.mtime`, look up `envelope.entries.get(key)`.
   - If present and `serde_json::from_value::<T>(val.clone())` succeeds, return `Ok(Some(cached))` without writing to disk (preserves cache file mtime).
   - Otherwise return `None`.
4. Compute outside any lock: `let computed = compute(path)?;`
   - If `compute` returns `Err`, return immediately without touching `cache_file`.
5. `persist_cached_entry(&cache_file, stat, key, &computed)`:
   - Serialize `computed` via `serde_json::to_value(&computed)` (if serialization fails, skip writing).
   - Acquire a stripe from `static WRITE_STRIPES: LazyLock<[Mutex<()>; 64]>` indexed by `cache_file` path hash modulo `64` (never held across `compute`).
   - Re-read `cache_file`: if it parses as `ObjectCacheEnvelope` with matching `size` and `mtime`, reuse `envelope.entries`; otherwise start a fresh `BTreeMap::new()`.
   - Insert `key.to_string() -> encoded_value`.
   - Write `ObjectCacheEnvelope` atomically via `datamile_fs::write_atomic(&cache_file, &json_str)`.

### `read_object_cached`

**File:** `core/datamile-cache/src/lib.rs`

```rust
impl ObjectFormat {
    const fn reader_key(self) -> &'static str {
        match self {
            Self::Json => "read_json",
            Self::Toml => "read_toml",
        }
    }
}
```

`read_object_cached` passes `"objects"` and `format.reader_key()` into `read_or_compute_cached`. Its public signature `(path: &Path, cache_root: &Path) -> Result<Value, CacheError>` stays unchanged, so `core/datamile-lua/src/functions/fs/mod.rs` (`create_fs_reader`) needs no signature update.

## Caller Updates

| Crate / File | Function | Namespace | Key |
| --- | --- | --- | --- |
| `core/datamile-cache/src/lib.rs` | `read_object_cached` | `"objects"` | `"read_json"` / `"read_toml"` |
| `core/datamile-audio/src/lib.rs` | `probe_file_cached` | `"objects"` (`OBJECT_CACHE_NAMESPACE`) | `"read_audio"` (`AUDIO_READER_KEY`) |
| `core/datamile-images/src/master.rs` | `render_master_cached` | `"objects"` (`MASTER_OBJECT_NAMESPACE`) | `"read_image"` (`IMAGE_READER_KEY`) |

## Edge Cases

| Case | Behaviour |
| --- | --- |
| File edited (`size` or `mtime` changed) | Envelope `(size, mtime)` mismatches; all stale `entries` drop, only requested `key` is recomputed, `<blake3(canon_path)>.json` is rewritten in place |
| Second reader inspects unchanged file | Existing `entries` preserved; new `key` inserted under striped mutex |
| Corrupt envelope JSON on disk | Treated as cache miss; overwritten cleanly once `compute` succeeds |
| Single entry fails `DeserializeOwned` for `T` | Only that `key` is recomputed; sibling `entries` survive |
| `compute` returns `Err` | Nothing written or deleted on disk |
| Missing target file | `fs::metadata` returns `NotFound` before cache lookup |
| Concurrent `rayon` workers reading same external file | Striped mutex around merge + `write_atomic` prevents lost keys and torn JSON |

---

## `specs/keyed-cache/tickets.md`

# Tickets: Keyed Object Cache

**Spec:** `specs/keyed-cache/spec.md`
**Blueprint:** `specs/keyed-cache/implement.md`

## #1: [ ] Keyed cache envelope in `datamile-cache` and callers

**Blocked by:** None
**Blueprint:** All sections of `specs/keyed-cache/implement.md`

### Scope
- `core/datamile-cache/src/lib.rs`
- `core/datamile-cache/src/tests.rs`
- `core/datamile-audio/src/lib.rs`, `core/datamile-audio/src/tests.rs`
- `core/datamile-images/src/master.rs`

### TDD Workflow
1. Write failing tests in `core/datamile-cache/src/tests.rs` (and update the two file-count/raw-blob assertions in `changed_size_or_mtime_invalidates_the_cache`, `read_or_compute_cached_rebuilds_corrupt_blobs`, and `corrupt_cache_entries_are_reparsed` to inspect the envelope):
   - Two distinct reader keys on the same file coexist inside `<blake3(canon_path)>.json` without overwriting each other.
   - Modifying the file on disk updates the single `<blake3(canon_path)>.json` file in place (blob count stays `1`) and invalidates all stale keys.
   - Corrupting one entry rebuilds only that key while preserving sibling entries.
   - Failing `compute` leaves the disk cache unwritten.
   - Concurrent threads writing distinct keys to the same path preserve all keys.
2. Observe failures via `devenv shell -- tests`.
3. Implement `ObjectCacheEnvelope`, `disk_cache_file`, `WRITE_STRIPES`, `read_or_compute_cached(..., key)`, and `ObjectFormat::reader_key` in `core/datamile-cache/src/lib.rs`.
4. Update `probe_file_cached` (`"read_audio"`) in `core/datamile-audio/src/lib.rs` (plus assertion in `core/datamile-audio/src/tests.rs`) and `render_master_cached` (`"read_image"`) in `core/datamile-images/src/master.rs`.

### Acceptance Criteria
- Cache filenames in `<cache_root>/<namespace>/` are `<blake3(canon_path)>.json`.
- `read_object_cached` stores JSON under `"read_json"` and TOML under `"read_toml"`; `probe_file_cached` uses `"read_audio"`; `render_master_cached` uses `"read_image"`.
- Warm hits never modify the cache file's mtime.
- `devenv shell -- format && devenv shell -- lint && devenv shell -- tests` passes cleanly.

