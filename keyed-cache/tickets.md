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

