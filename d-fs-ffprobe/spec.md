# Specification: `datamile-ffprobe` & `d.fs.ffprobe`

## 1. Goal & Scope

Add in-engine `ffprobe` media inspection to Datamile via a dedicated `datamile-ffprobe` crate and expose it in the Lua standard library as `d.fs.ffprobe(path, opts?)` (and `datamile.fs.ffprobe`).

- **Single-target, pure WYSIWYG:** Returns a single Lua table mirroring `ffprobe -print_format json` verbatim—no key renaming, no tag lowercasing, no string-to-number coercion, and no `0`/`1`-to-boolean conversion.
- **Any playable media target:** Probes regular media files (audio, video, images, containers, playlists) as well as whole playable disc structures (`BDMV`, `VIDEO_TS`).
- **Fast by default, deep only when requested:** Default probes read headers/container metadata only (`format`, `streams`, `chapters`, `programs`, `stream_groups`) and cache results on disk and per-entity in RAM. Packet/frame-decoding inspection is strictly opt-in via `opts`.

---

## 2. Crate & Environment Architecture

### 2.1 Environment (`devenv.nix`)
- Add `pkgs.ffmpeg-full` to `packages` in `devenv.nix`.
  - Provides `ffprobe` compiled with full container/codec/protocol support (`libbluray`, `libdvdnav`, `libdvdread`, `libdav1d`, `libjxl`, `libopenmpt`, `libcdio`, `libaribcaption`, etc.).
  - GPLv3+ (`ffmpeg-full`, no `withUnfree` required) is compatible with `AGPL-3.0-only`.
- No `libclang` or C FFI binding crates (`rsmpeg`, `ffmpeg-next`, `ez-ffmpeg`) are added for probing:
  - Crash/leak isolation: a corrupt media file cannot segfault `datamile server`.
  - Instant upgradeability: swapping `ffmpeg-full` in Nix requires zero Rust recompilation.
  - Zero `WTFPL` license violations in `deny.toml`.

### 2.2 Workspace Wiring (`Cargo.toml`)
- Add `"core/datamile-ffprobe"` to `[workspace].members`.
- Add `datamile-ffprobe = { path = "core/datamile-ffprobe" }` to `[workspace.dependencies]`.
- `datamile-ffprobe` dependencies: `datamile-cache`, `datamile-fs`, `anyhow`, `blake3`, `serde`, `serde_json`, `thiserror`. Zero dependency on `mlua`, `datamile-lua`, or media-domain concepts.
- `core/datamile-lua` depends on `datamile-ffprobe` and registers `d.fs.ffprobe` inside `core/datamile-lua/src/functions/fs/mod.rs`.

---

## 3. `datamile-ffprobe` Rust Public API

All code adheres to `CODING_STANDARDS.md` (no `fn get_*`, enums instead of booleans for function parameters, `{}` on all `if` blocks, `unwrap_used = deny`, `cognitive_complexity <= 15`).

### 3.1 Input Classification (`ProbeTarget`)

```rust
pub enum ProbeTarget {
    File(PathBuf),
    BlurayDisc { root: PathBuf }, // directory BDMV/index.bdmv
    DvdDisc { root: PathBuf },    // directory VIDEO_TS/VIDEO_TS.IFO
}
```

Resolution rules for `resolve_target(path: &Path) -> Result<ProbeTarget, FfprobeError>`:
1. Regular file -> `ProbeTarget::File(canonical_path)`.
2. Directory:
   - If `<dir>/BDMV/index.bdmv` exists -> `BlurayDisc { root: dir }`.
   - Else if `dir.file_name() == Some("BDMV")` and `<dir>/index.bdmv` exists -> `BlurayDisc { root: dir.parent() }` (matches `mpv` ergonomics while satisfying `libbluray`'s requirement for the disc parent).
   - Else if `<dir>/VIDEO_TS/VIDEO_TS.IFO` exists -> `DvdDisc { root: dir }`.
   - Else if `dir.file_name() == Some("VIDEO_TS")` and `<dir>/VIDEO_TS.IFO` exists -> `DvdDisc { root: dir.parent() }`.
   - Otherwise -> `Err(FfprobeError::UnsupportedDirectory { path })` (`d.fs.ffprobe` never acts like `d.fs.files`).

### 3.2 Options (`ProbeOptions`)

```rust
pub enum FrameAnalysis {
    Disabled,
    Enabled,
}

pub enum CountMode {
    Disabled,
    Enabled,
}

pub struct ProbeOptions {
    // Deep / decoding analysis (strictly opt-in; all off by default)
    pub analyze_frames: FrameAnalysis,   // -analyze_frames
    pub count_frames: CountMode,         // -count_frames
    pub count_packets: CountMode,        // -count_packets
    pub show_frames: bool,               // -show_frames
    pub show_packets: bool,              // -show_packets
    pub show_data: bool,                 // -show_data
    pub show_data_hash: Option<String>,  // -show_data_hash <alg> (e.g. "CRC32", "MD5", "SHA256")
    pub read_intervals: Option<String>,  // -read_intervals <spec> (e.g. "%+#10")

    // Demuxer / probe tuning
    pub probesize: Option<u64>,          // -probesize <bytes>
    pub analyzeduration: Option<u64>,    // -analyzeduration <microseconds>

    // Disc selection (valid for BlurayDisc / DvdDisc)
    pub playlist: Option<u32>,           // bluray: -playlist <n>
    pub angle: Option<u32>,              // bluray / dvdvideo: -angle <n>
    pub title: Option<u32>,              // dvdvideo: -title <n>
    pub chapter_start: Option<u32>,      // dvdvideo: -chapter_start <n>
    pub chapter_end: Option<u32>,        // dvdvideo: -chapter_end <n>

    // Execution control
    pub timeout_ms: u64,                 // default: 10_000 (header probe) / 60_000 (when deep flags enabled)
}
```

### 3.3 Core Entry Points

- `probe(path: &Path, opts: &ProbeOptions) -> Result<serde_json::Value, FfprobeError>`
  Runs `ffprobe` directly via `std::process::Command` (no `sh -c`) and parses stdout JSON verbatim.
- `probe_cached(path: &Path, cache_root: &Path, opts: &ProbeOptions) -> Result<serde_json::Value, FfprobeError>`
  Resolves the target fingerprint + options digest, serves from `<cache_root>/ffprobe/<key>.json` on hit, or probes + writes atomically on miss.
- `disc_dependency_files(target: &ProbeTarget) -> Vec<PathBuf>`
  Returns dependency files to register in `EngineContext` for external disc targets.

---

## 4. Subprocess Invocation & Flags

Executed directly via `std::process::Command::new(ffprobe_bin())` where `ffprobe_bin()` checks `DATAMILE_FFPROBE_BIN` env var and falls back to `"ffprobe"`.

**Base arguments (always present):**
```text
-v error
-print_format json
-show_format
-show_streams
-show_chapters
-show_programs
-show_stream_groups
```

**Conditional arguments (only appended when set in `ProbeOptions`):**
- `analyze_frames == Enabled` -> `-analyze_frames`
- `count_frames == Enabled` -> `-count_frames`
- `count_packets == Enabled` -> `-count_packets`
- `show_frames` -> `-show_frames`
- `show_packets` -> `-show_packets`
- `show_data` -> `-show_data`
- `show_data_hash = Some(alg)` -> `-show_data_hash <alg>`
- `read_intervals = Some(spec)` -> `-read_intervals <spec>`
- `probesize = Some(n)` -> `-probesize <n>`
- `analyzeduration = Some(n)` -> `-analyzeduration <n>`

**Input target arguments:**
- `ProbeTarget::File(p)` -> `["-i", p]` (note: prefix `file:` if path starts with `-` or contains protocol-like `:`? Better: `p.as_os_str()` with `-i`—Wait: in FFmpeg `foo:bar.mp3` can be misparsed as a protocol! Using `file:<abs_canonical_path>` or checking `canonical_path` guarantees local files are never misparsed as protocols, while `bluray:<root>` and `-f dvdvideo -i <root>` target discs explicitly.)
  - Wait—verify `file:` quirk: `ffprobe -i file:/abs/path/song:1.mp3` works for any filename containing `:`, whereas `ffprobe -i /abs/path/song:1.mp3` can fail on `:`. Passing `format!("file:{}", canon.display())` for `ProbeTarget::File` avoids colon-in-filename bugs while keeping `format.filename` clean (`ffprobe` strips or keeps `file:`; wait: `ffprobe` sets `format.filename` to the exact `-i` string! If `format.filename` has `file:` prepended when there is no colon, that's less WYSIWYG. Only prepend `file:` if the path does not start with `/`—since `canonicalize()` always starts with `/`, `/abs/path/foo:bar.flac` is treated as a file by FFmpeg unless it starts with `scheme:`. Actually FFmpeg checks `strchr(filename, ':')` BEFORE checking leading `/` only when there's no `/` before `:`! So `/abs/path/01:02.flac` has `/` before `:`, which FFmpeg always treats as a local file!). Passing canonical absolute path directly keeps `format.filename` cleanly as `/abs/path/...`.
- `ProbeTarget::BlurayDisc { root }`:
  - Append `-playlist <n>` if `opts.playlist` is set, `-angle <n>` if `opts.angle` is set.
  - Input: `format!("bluray:{}", root.display())`.
- `ProbeTarget::DvdDisc { root }`:
  - Append `-f dvdvideo`, optional `-title <n>`, `-angle <n>`, `-chapter_start <n>`, `-chapter_end <n>`.
  - Input: `["-i", root]`.

**Process timeout & stdio:**
- `stdin(Stdio::null())`, `stdout(Stdio::piped())`, `stderr(Stdio::piped())`.
- Drain `stdout`/`stderr` concurrently (threads, same pattern as `d.system`) so large `-show_frames` / `-show_packets` payloads never deadlock OS pipe buffers.
- Poll `try_wait()` until `timeout_ms`; on timeout, `child.kill()` + `child.wait()`, returning `FfprobeError::Timeout`.

---

## 5. Lua API Contract (`d.fs.ffprobe`)

### 5.1 Signature
```lua
local probe = d.fs.ffprobe(path, opts)
```
- Registered in `core/datamile-lua/src/functions/fs/mod.rs` as `d.fs.ffprobe` (also accessible via `datamile.fs.ffprobe`).
- Path handling:
  - `nil` or empty/whitespace string -> returns `nil`.
  - Expands `~` via `datamile_fs::expand_path`.
  - Runs `EngineContext::record_dependency(&path)` -> if `CompileGuard` is active and path is a `*.lock.json`, immediately errors (`"compile cannot read lock file ...; a lock is never an input"`).
  - Non-existent path -> returns `nil` (matching `d.fs.read`, `d.fs.read_json`, `d.fs.read_toml`).
- `opts` validation:
  - Optional (`nil` or `table`). Non-table `opts` raises a Lua error.
  - Unknown option keys raise a Lua error (fail-fast, matching `d.fs.roots`).
  - Accepted keys match `ProbeOptions`:
    - `analyze_frames`: `boolean` (default `false`)
    - `count_frames`: `boolean` (default `false`)
    - `count_packets`: `boolean` (default `false`)
    - `show_frames`: `boolean` (default `false`)
    - `show_packets`: `boolean` (default `false`)
    - `show_data`: `boolean` (default `false`)
    - `show_data_hash`: `string` (optional)
    - `read_intervals`: `string` (optional)
    - `probesize`: `integer` (optional)
    - `analyzeduration`: `integer` (optional)
    - `playlist`: `integer` (optional)
    - `angle`: `integer` (optional)
    - `title`: `integer` (optional)
    - `chapter_start`: `integer` (optional)
    - `chapter_end`: `integer` (optional)
    - `timeout_ms`: `integer` (optional)

### 5.2 WYSIWYG Data Model
The returned Lua table is a **direct serialization of `ffprobe`'s JSON output** via `LuaRuntime::serialize_options()` (`serialize_none_to_null(false)`, `serialize_unit_to_null(false)`):

- **Zero normalization:**
  - `format`, `streams`, `chapters`, `programs`, `stream_groups` (plus `frames` / `packets` when opted in) keep exact `ffprobe` structure and field names.
  - String fields (`"duration": "183.420000"`, `"bit_rate": "320000"`, `"sample_rate": "48000"`, `"r_frame_rate": "24000/1001"`) stay strings verbatim.
  - `disposition` flags stay `0` / `1` integers verbatim.
  - `tags` keys and values keep exact container casing verbatim.
- **Deterministic array/key behavior:**
  - `streams`, `chapters`, `programs`, `stream_groups` (and `frames`/`packets` if requested) are 1-indexed Lua arrays.
  - `serde_json` (with `preserve_order` enabled in workspace) preserves `ffprobe`'s exact field order; cached JSON sorts keys deterministically only if needed for disk byte stability (or preserves `ffprobe` order directly).

Example usage in Lua (`init.lua` / `movie.lua` / `album.lua`):
```lua
-- Fast header probe (cached on disk + in entity memo)
local p = d.fs.ffprobe(ctx.path)
local video = p.streams[1]
local duration_sec = tonumber(p.format.duration)
local is_default = video.disposition.default == 1
local lang = d.get(video, "tags.language")

-- Blu-ray / DVD disc directory
local bd = d.fs.ffprobe("/library/Movies/Akira (1988)/BDMV")
local main_title = d.get(bd, "format.tags.title")

-- Opt-in deep probe (e.g. frame counting or closed caption detection)
local deep = d.fs.ffprobe(ctx.path, {
  analyze_frames = true,
  read_intervals = "%+#5",
})
```

---

## 6. Caching, Memoization, Dependency Tracking & Performance

### 6.1 Three-Layer Caching
1. **Per-entity RAM memo (`EngineContext::memo`):**
   - Keyed by `(format!("ffprobe:{opts_hash}"), canonical_path)` via `read_with_entity_memo`.
   - Repeated `d.fs.ffprobe(path, opts)` calls inside the same entity pass (`ctx`, `.tag`, `.object`, child nodes) convert JSON to Lua tables **once** and reuse the Lua value.
   - Memo is cleared between entities (`clear_entity_memo()`).
2. **Disk cache (`<cache_root>/ffprobe/<blake3>.json`):**
   - Dedicated `"ffprobe"` namespace under `cache_root` (isolated from `"objects"` used by `datamile-audio`, `datamile-images`, and `read_object_cached`).
   - Cache key hashes:
     - Schema tag (`"v1"`)
     - Canonical target path
     - Target fingerprint:
       - `File`: `(byte_size, mtime_nanos)` from `FileStat`
       - `BlurayDisc` / `DvdDisc`: sorted `(relative_path, byte_size, mtime_nanos)` map from `datamile_cache::walk_files(&disc_root)`
     - Canonical `opts_hash` (digest of `ProbeOptions`, excluding `timeout_ms` so timeout tuning does not bust caches).
   - Written atomically via `datamile_fs::write_atomic`. Corrupt cache files are dropped and rebuilt transparently.
   - Warm hits spawn **0 subprocesses** and never invoke `ffprobe`.
3. **Parallelism across entities:**
   - `datamile update` already compiles dirty entities in parallel across `rayon` workers, so cold `d.fs.ffprobe` calls scale linearly across CPU cores automatically without nesting thread pools inside `d.fs.ffprobe`.

### 6.2 Hot-Reload Dependency Tracking
- For `ProbeTarget::File(canon)`: `EngineContext::record_dependency(&canon)` records the file (if outside the entity dir, `ExternalIndex` watches its parent and recompiles the entity on change).
- For `ProbeTarget::BlurayDisc` / `DvdDisc`:
  - Inside an entity dir: `walk_files(&root.dir)` in `datamile-cache` already tracks all files in the disc folder for dirty detection.
  - Outside an entity dir: `record_dependency` records the disc's metadata files (`BDMV/index.bdmv`, `BDMV/MovieObject.bdmv`, `BDMV/PLAYLIST/*.mpls`, or `VIDEO_TS/*.IFO`).

---

## 7. Error Handling & Edge Cases

- **Missing `ffprobe` binary:** Clear error (`"failed to execute ffprobe: ..."`).
- **Corrupt / non-media file:** Non-zero `ffprobe` exit status -> `FfprobeError::ProcessFailed { path, status, stderr }` surfaced as a Lua error (consistent with `d.fs.read_json` / `d.fs.read_toml`; callers wanting soft failure can use `pcall(d.fs.ffprobe, path)`).
- **Non-disc directory:** `FfprobeError::UnsupportedDirectory` surfaced as a Lua error.
- **Lock file during compile:** Rejected by `CompileGuard` before any stat/cache/process call.
- **Timeout:** Process killed cleanly after `timeout_ms`, pipes joined, `FfprobeError::Timeout` returned.
- **Large outputs (`show_frames` / `show_packets`):** Concurrent stdout/stderr reader threads prevent pipe deadlocks; `show_frames` / `show_packets` opt-in responses still serialize cleanly into Lua tables.

---

## 8. Verification Plan

1. **Unit & Integration Tests (`core/datamile-ffprobe/src/tests.rs`):**
   - Resolve `File`, `BlurayDisc` (both `<disc>` and `<disc>/BDMV`), `DvdDisc` (both `<disc>` and `<disc>/VIDEO_TS`), and reject plain directories.
   - Real `ffprobe` execution against the existing MP3 fixture (`actions/rust/embed/tests/fixtures/full_test.mp3`) and a generated PNG verifying pure WYSIWYG fields (numeric strings remain strings, `disposition` remains `0`/`1`, tags keep original casing, `programs`/`stream_groups` present).
   - Opt-in deep flags (`count_frames`, `count_packets`, `show_frames`, `read_intervals`) alter the `opts_hash` and produce distinct cached entries without colliding with default probes.
   - Cache hit avoids spawning `ffprobe` (verified by changing `DATAMILE_FFPROBE_BIN` to a non-existent binary after warming the cache), and mtime/size changes invalidate the cache.
   - Timeout kills a hanging probe command cleanly.
2. **Lua Runtime Tests (`core/datamile-lua/src/functions/fs/tests.rs`):**
   - `d.fs.ffprobe(nil)` / `d.fs.ffprobe("")` / `d.fs.ffprobe(missing)` return `nil`.
   - `d.fs.ffprobe` alias parity (`d.fs.ffprobe == datamile.fs.ffprobe`).
   - Unknown `opts` keys rejected with an error.
   - `CompileGuard` blocks `d.fs.ffprobe(".../album.lock.json")` while compiling.
   - Per-entity memoization + dependency recording (`take_dependencies`).
3. **Workspace Gate:**
   - `devenv shell -- format`
   - `devenv shell -- lint`
   - `devenv shell -- tests`
