# Tickets: Image Edit

**Spec:** `specs/image/spec.md`
**Blueprint:** `specs/image/implement.md`
**Requires:** `specs/keyed-cache` (`#1` landed)

## #1: [ ] Identity master rendering, header-first probe, and 1:1 unification

**Blocked by:** `specs/keyed-cache` #1
**Blueprint:** `specs/image/implement.md` §1

### Scope
- `core/datamile-images/src/codec.rs`, `master.rs`, `lib.rs`, `tests.rs`
- Minimal call-site signature updates in `core/datamile-media/src/compiler.rs` and `core/datamile-server/src/api/images.rs` so the workspace compiles cleanly (wrapping existing `ImageSpec` in `Some(...)`)

### TDD Workflow
1. Write failing tests in `core/datamile-images/src/tests.rs`:
   - `compute_image_address` gives distinct addresses for `None` vs `Some(spec)`, and identical addresses for omitted vs explicit `catmullrom` (`FilterType::CatmullRom`).
   - Identity master of an RGBA PNG writes 4-channel QOI preserving exact dimensions and alpha; RGB / `Luma8` writes 3-channel QOI; `LumaA8` writes 4-channel QOI.
   - Identity master larger than `MAX_IMAGE_DIMENSION` (`4096`) renders without error and produces derivatives when `size = None` or `size <= 4096`.
   - A 1:1 `Some(spec)` matching source dimensions collapses to the identity address (`edit: None`) and skips resampling.
   - `render_master_cached` delegates to `write_master_qoi`, is idempotent, and cold-cache rebuild via `write_master_qoi(..., None)` produces byte-identical QOI.
   - `probe_image_cached` skips full pixel decoding, caches under `"read_image"` in `objects/`, rejects non-images and `0`-dimension headers without caching, and succeeds on misnamed images (e.g., JPEG content with `.png` extension).
2. Observe failures via `devenv shell -- tests`.
3. Implement §1 in `datamile-images` and update call sites in `compiler.rs` and `api/images.rs`.

### Acceptance Criteria
- `render_master_from_file`, `render_master_cached`, `write_master_qoi`, and `compute_image_address` accept `Option<&ImageSpec>`.
- `probe_source` validates headers before hashing raw bytes via `std::io::copy`.
- `devenv shell -- format && devenv shell -- lint && devenv shell -- tests` passes cleanly.

---

## #2: [ ] Optional `edit` validation, lock shape, and daemon cold-cache rebuild

**Blocked by:** #1
**Blueprint:** `specs/image/implement.md` §2, §3.1, §3.2, §4

### Scope
- `core/datamile-logic/src/engine.rs`, `lib.rs`, `tests.rs`
- `core/datamile-media/src/compiler.rs`, `ingest.rs`, `tests.rs`
- `core/datamile-server/src/api/images.rs`, `tests.rs`

### TDD Workflow
1. Write failing tests:
   - `core/datamile-media/src/tests.rs`:
     - Image with no `edit` compiles to a lock entry matching PNG dimensions and omitting `"edit"`, with matching `master.qoi` dimensions.
     - Image with resizing `edit` (with explicit `filter` and with defaulted `filter`) writes `"edit": { fit, filter, width, height }`; 1:1 `edit` collapses to identity address and omits `"edit"`.
     - Invalid shapes fail compile naming `image '<namespace>'`: `edit = {}`, `edit` without `fit`, non-table `edit`, unknown key inside `edit`, unknown top-level key, top-level `fit` or `filter`, non-table image spec, and invalid `sources`; meanwhile `{ sources = nil }` (`{}`) emits no entry and `{ edit = { fit = { "crop", 0, 0 } }, sources = nil }` still fails.
     - Undecodable source file is omitted without failing the compile; master write I/O failure fails logging/naming the image namespace and source path.
   - `core/datamile-server/src/tests.rs`:
     - Cold-cache rebuild for `ImageSpecMeta { edit: None }` recovers an identity `master.qoi` (preserving RGBA channels).
2. Observe failures via `devenv shell -- tests`.
3. Implement `ImageSpecMeta` / `ImageEditMeta` in `datamile-logic`, strict `parse_image_spec` + `"edit"` lock serialization + error context in `compiler.rs`, optional `"edit"` parsing in `ingest.rs`, and `api/images.rs` rebuild.

### Acceptance Criteria
- Lock entries omit `"edit"` on identity/1:1 images and include populated `"edit"` otherwise.
- Strict schema validation matches §3.1 across all valid and invalid table shapes.
- `devenv shell -- format && devenv shell -- lint && devenv shell -- tests` passes cleanly.

---

## #3: [ ] `d.fs.read_image` injection, hot-reload integration, and docs

**Blocked by:** #2
**Blueprint:** `specs/image/implement.md` §3.3, §5

### Scope
- `core/datamile-media/src/lua_bridge.rs`, `tests.rs`
- `GLOSSARY.md`, `docs/lua-api.md`

### TDD Workflow
1. Write failing tests in `core/datamile-media/src/tests.rs`:
   - `d.fs.read_image` (and `datamile.fs.read_image`) returns `{ width, height, format }` for valid PNG/JPEG files and reuses the `"read_image"` probe in `objects/` with `render_master_cached`.
   - Hook branching on `d.fs.read_image` (copy small, resize large) produces an identity namespace and a resized namespace with expected dimensions.
   - `d.fs.read_image` returns `nil` on `nil`, `""`, directory, missing path, and non-image text file without failing the compile or writing to `objects/`.
   - `d.fs.read_image` is memoized per entity, rejects `*.lock.json` under `CompileGuard`, and records external image dependencies so replacing an external cover triggers hot-reload recompilation.
2. Observe failures via `devenv shell -- tests`.
3. Register `read_image` in `core/datamile-media/src/lua_bridge.rs` and update `GLOSSARY.md` and `docs/lua-api.md`.

### Acceptance Criteria
- `datamile-lua` gains zero dependency on `datamile-images` or image codec crates.
- `d.fs.read_image` shares memo, dependency tracking, and `CompileGuard` semantics with `d.fs.read_audio`.
- `GLOSSARY.md` defines **Image master**, **Image address**, and **Derivative**; `docs/lua-api.md` reflects `d.fs.read_image` and `edit`.
- `devenv shell -- format && devenv shell -- lint && devenv shell -- tests` passes cleanly.

