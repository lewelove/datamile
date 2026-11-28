# Spec: Image Edit

## Problem Statement

Every **Image** on an **Entity** or **Node** must declare a `fit` tuple and a `filter` string. Both are mandatory. There is no way to say "copy this cover to the master cache untouched", and no way to say "only shrink it if it is already too big". A user who wants a lossless copy has to pick a `fit` mode and a resampling filter that silently change the pixels. A user who wants a size cap has to guess a target size before knowing the source size, because **Compile** hooks cannot read image dimensions.

The result is that the only honest way to render a cover is to crop or scale every source, whether or not the source needs it.

## Solution

Make the whole resize step optional, and give **Compile** hooks a cached way to read image metadata so they can decide.

- An **Image** with no `edit` key produces a master that is a direct QOI copy of the source: same width, same height, no resampling.
- An **Image** with `edit = { fit = { "mode", w, h }, filter = "..." }` produces a resized master, except when the resolved dimensions already equal the source dimensions, in which case it collapses to the same direct QOI copy. `filter` becomes optional inside `edit` and defaults to `catmullrom`.
- `d.fs.read_image(path)` returns the source width, height, and format. Hooks use it to branch: copy when the source is already small enough, resize when it is not.

`fit` and `filter` keep their current names, values, and validation. They move inside `edit` so that their absence means "do not touch the pixels".

## User Stories

1. As a user, I want an **Image** with no `edit` to produce a master that is a direct QOI copy of the source, so that I can serve artwork without resampling it.
2. As a user, I want the copy to keep the source width and height, so that I can rely on the master geometry matching the file on disk.
3. As a user, I want the copy to keep the source alpha channel, so that transparent PNG covers are not flattened onto black.
4. As a user, I want the copy to preserve the source pixels exactly at 8 bits per channel, so that I can compare a master against its source.
5. As a user, I want an **Image** with `edit` to resize using `fit` and `filter` (with 1:1 no-op `edit`s resolving to the identity master), so that resized covers behave predictably while matching covers are not resampled.
6. As a user, I want `filter` to be optional inside `edit`, so that a single resampling choice is not mandatory when I do not care about it.
7. As a user, I want a missing `filter` to default to `catmullrom`, so that the default is the same one the **Daemon** already uses for derivatives.
8. As a user, I want `edit` to be optional per **Image**, so that one **Entity** can have a raw copy namespace and a resized namespace at the same time.
9. As a user, I want `d.fs.read_image(path)` to return the source width, height, and format, so that a **Compile** hook can decide whether to resize.
10. As a user, I want `d.fs.read_image` on a missing or empty path to return `nil`, so that a hook can branch without `pcall`.
11. As a user, I want `d.fs.read_image` on a file that is not an image to return `nil`, so that a stray file in a candidate list is skipped instead of failing the **Compile**.
12. As a user, I want `d.fs.read_image` to probe headers and share the keyed object cache with master rendering, so that reading dimensions avoids pixel decoding and never triggers a second probe of the same file.
13. As a user, I want `d.fs.read_image` memoized per **Entity**, so that several hooks reading the same cover pay for it once.
14. As a user, I want `d.fs.read_image` to record a dependency, so that replacing an external cover triggers a recompile through the **External index**.
15. As a user, I want a hook that copies small sources and resizes large ones, so that I can set an upper bound on master size without touching small files.
16. As a user, I want `edit = {}` to fail the **Compile** with a message naming the **Image**, so that a table I forgot to fill does not silently copy the source.
17. As a user, I want `edit` without `fit` to fail the **Compile** naming the **Image**, so that I learn the rule once and early.
18. As a user, I want an unknown key on the **Image** table or inside `edit` to fail the **Compile**, so that a typo does not become a silent default or identity copy.
19. As a user, I want a top-level `fit` or `filter` to fail the **Compile** with a message telling me to move it inside `edit`, so that there is only one spelling.
20. As a user, I want an **Image** whose sources all fail to decode to produce no entry instead of failing the **Compile**, so that one bad file does not block an **Entity**.
21. As a user, I want an identity master and a resized master to occupy distinct addresses (while a 1:1 no-op `edit` shares the identity address), so that resized and unresized blobs never serve each other's bytes and 1:1 covers are not stored twice.
22. As a user, I want the **Daemon** to rebuild a missing identity master as a copy, so that a wiped cache serves the same bytes the **Compile** produced.
23. As a user, I want the **Lock** to omit `edit` when no edit was applied, so that the **Daemon** and the **Entity index** can recover an identity master without the **Compile** hook.
24. As a user, I want derivatives of an identity master to keep working for every wire format, so that the **Interface** is unaffected.
25. As a user, I want an identity master larger than the maximum dimension to be allowed, so that a large scan is copied instead of refused.
26. As a user, I want the log and error to name the **Image** and the source when a master write fails, so that I can find the bad file.

## Implementation Decisions

### The `edit` field

`edit` is a presence switch, not a new vocabulary. Its contents are `fit` and `filter`.

- Absent -> identity master. **Compile** hooks do not need to declare anything new.
- Present -> must be strictly either `edit = { fit = { "mode", x, y }, filter = "filter" }` or `edit = { fit = { "mode", x, y } }`, where `filter` defaults to `catmullrom`. All fields present must be valid.
- Top-level **Image** tables allow only `edit` and `sources`. Top-level `fit` or `filter` fails with a message telling the user to move it inside `edit`; any other top-level key, any unknown key inside `edit`, `edit = {}` (including Lua `{}` serialized as `[]`), `edit` without `fit`, a non-table `edit`, invalid `sources`, and non-table **Image** specs all fail the **Compile** with a message naming the **Image**.
- `{ sources = nil }` evaluates to an empty table `{}` in Lua (`[]` in JSON) and remains valid (emitting no entries, including inside a list of **Image** specs). Validation of `edit` runs before checking `sources`, so an invalid `edit` still fails when `sources` is `nil`.

The dimension range check (`1..=4096`) applies only when `edit` is present. An identity master has no target dimensions.

### Optional spec at the render boundary

The type that carries a render request becomes optional rather than gaining a `"none"` variant with meaningless dimensions. Enums are preferred over booleans in this codebase, and here the honest type for "do as defined / do nothing" is absence:

```rust
render_master_from_file(source, spec: Option<&ImageSpec>, cache_root)
render_master_cached(source, spec: Option<&ImageSpec>, cache_root)
write_master_qoi(source, master_qoi_path, spec: Option<&ImageSpec>)
compute_image_address(spec: Option<&ImageSpec>, source_hash_bytes) -> String
```

The same optional value is threaded from the compiler, through the **Daemon**'s cold-cache rebuild, into the image crate, so all three paths agree by construction.

### Identity rendering & 1:1 unification

After probing `(probe.width, probe.height)`, `render_master_cached` normalizes `spec`: if `spec` is `Some(s)` and `calculate_rendered_dimensions` equals `(probe.width, probe.height)`, the effective spec collapses to `None` before hashing and rendering. Omitting `edit` and passing a 1:1 `edit` (such as `{ fit = { "inside", info.width, info.height } }`) produce the exact same address, master bytes, and lock entry.

The identity path decodes the source using content-based format detection (`ImageReader::open(...).with_guessed_format()?.decode()`), matching `probe_source` so misnamed files do not diverge between probing and rendering. It converts via `img.color().has_alpha()` (`into_rgba8()` for 4 channels, `into_rgb8()` for 3 channels) and encodes QOI with that channel count, handling opaque, alpha, grayscale, and 16-bit sources uniformly.

The master save function currently exists twice: once inside the master render and once as the **Daemon**'s lazy fallback. The render is changed to call `write_master_qoi`. This removes a copy of the decode-save body and guarantees that a rebuild after a wiped cache produces the exact bytes the **Compile** produced. When `write_master_qoi` fails with an I/O or resize error, `compiler.rs` attaches the **Image** namespace and source path so the failure log identifies both.

### Address derivation

The address hashes the resolved effective spec and the source content. Identity (including collapsed 1:1 edits) hashes a distinct `"none"` tag with no dimensions, so an identity master can never collide with a resized master. When `filter` is omitted inside `edit`, the resolved default (`catmullrom`) is hashed, so an omitted filter and an explicit `catmullrom` share one address.

### Lock shape

The spec metadata that travels from the **Lock** into the **Daemon**'s lookup mirrors the Lua shape, so "no edit" survives a round trip through JSON:

```rust
struct ImageSpecMeta { edit: Option<ImageEditMeta> }
struct ImageEditMeta { fit: String, filter: String, target_width: u32, target_height: u32 }
```

In `<media_type>.lock.json`, top-level `width` and `height` remain the rendered dimensions. When an edit was applied, the image entry includes `"edit": { "fit": ..., "filter": ..., "width": target_width, "height": target_height }`. When no edit was applied (omitted in Lua or collapsed as 1:1), `"edit"` is omitted—matching `strip_empty_values`, which strips nulls across the **Lock**. The **Daemon** reads a missing `"edit"` as `None` when rebuilding a missing master, which means one branch and no special-case spec.

### The metadata reader

`d.fs.read_image(path)` returns a flat table with `width`, `height`, and `format`, where `format` is the lowercased decoder name the master probe already records. It returns `nil` for a missing, empty, non-file, or undecodable path without raising or writing a cache entry.

`d.fs.read_image` is injected by `datamile-media` via `runtime.register_fs_function("read_image", ...)` alongside `d.fs.read_audio`, keeping `datamile-lua` blind to `datamile-images` (documented in `docs/lua-api.md`). It records a dependency via `record_dependency` *before* checking `is_file()` or catching decode errors, so `CompileGuard` still blocks `*.lock.json` paths and external covers still enter the **External index**. It is memoized per **Entity** through `read_with_entity_memo`.

`probe_source` probes the image header first (`BufReader` + `ImageReader::with_guessed_format().into_dimensions()`, rejecting `0` dimensions) before reading the raw file bytes to compute `blake3` `raw_hash`. Non-image files fail during the header check without reading the whole file or touching the cache, and valid images avoid pixel decoding for both `d.fs.read_image` and warm renders. Both `d.fs.read_image` and `render_master_cached` share the `"read_image"` slot in the keyed object cache under `objects/`.

### Preserved behaviour

An **Image** whose sources all fail to decode still produces no entry, and the **Compile** still succeeds. `d.fs.read_image` returns `nil` for the same files, so the two agree.

Derivative rendering is unchanged. An identity master decodes to RGB for derivative output, because derivative rendering uses RGB across all wire formats.

## Testing Decisions

A good test drives the feature from the outside and asserts observable output. For this feature that means: the **Lock** an **Entity** compiles to, and the bytes of the `master.qoi` written to the cache. Tests do not assert internal function calls, and they do not restate the parse rules twice.

### Primary seam: media compile

One seam covers the whole feature, and it already exists. The media test harness builds a config directory with a Lua **Media root**, a library with an **Entity dir**, a real PNG cover, and a cache directory, then compiles one **Entity** and inspects the resulting **Lock**.

New tests at this seam:

- An **Image** with no `edit` compiles to a **Lock** entry whose width and height equal the PNG's and omits `edit`. The master at its address has the same dimensions.
- The same **Image** with a resizing `edit` writes a populated `edit` and matches the resized output, while a 1:1 `edit` matching the source dimensions collapses to the identity address and omits `edit`.
- `edit = {}`, `edit` without `fit`, an unknown key inside `edit`, an unknown top-level key, a non-table spec, invalid `sources`, and a top-level `fit` or `filter` each fail the **Compile** with a message naming the **Image**, in the same style as the existing invalid-fit test.
- A hook that calls `d.fs.read_image` and returns no `edit` for a small source and an `edit` for a large one produces two different namespaces with the expected dimensions.
- A hook calling `d.fs.read_image` on `nil`, a missing path, and a text file gets `nil` without failing the **Compile**, while reading `*.lock.json` still fails under `CompileGuard` and replacing an external image triggers hot reload.

### Secondary seam: image crate

The image crate already has unit tests for address stability, geometry per fit mode, master and derivative round trip, render idempotency, and cache reuse after a wiped master. Additions there:

- Identity and resize produce different addresses for the same source; a 1:1 resize unifies onto the identity address.
- An omitted filter and an explicit `catmullrom` produce the same address.
- An identity master of an RGBA source records four channels and the same width and height as the source.
- An identity master of an RGB or grayscale (`Luma8`) source records three channels (and `LumaA8` records four).
- A second identity render writes nothing, and a deleted identity master is rebuilt byte-identically by the lazy fallback.
- An identity **Image** whose source is not decodable returns a decode error without reading/caching an invalid entry, which the compile seam turns into an omitted entry.

### Prior art

The compile seam follows `compile_emits_physical_and_virtual_nodes_and_images` and `invalid_image_fit_fails_the_compile`. The image crate tests follow `compute_image_address_is_deterministic_and_field_sensitive`, `master_and_derivative_round_trip`, `render_master_from_file_is_idempotent`, and `cached_render_reuses_probe_and_rebuilds_missing_master`. The reader tests follow `read_audio` injection in `datamile-media` and the existing `d.fs` reader tests for missing paths, aliasing, memoization, and dependency capture.

## Out of Scope

- Any new fit mode, resize operation, or size-cap keyword. The upper bound is expressed in Lua with `d.fs.read_image`, not in the image schema.
- The existing behaviour where a fit target larger than the source upscales the image. Untouched. Hooks that read dimensions can avoid it.
- The existing behaviour where a requested derivative larger than the master upscales. Untouched.
- EXIF orientation. Not applied today, not applied after this change. A phone JPEG with an orientation tag still renders in its stored orientation.
- Bit depths above 8 per channel. Converted down. The source file remains on disk, so the master is a render cache and not an archive.
- Unifying `d.fs.read_image` with `d.fs.ffprobe` behind one metadata reader. `d.fs.ffprobe` returns verbatim `ffprobe` JSON; this reader is flat and normalised. They stay separate.
- Readers for audio and video metadata.

## Further Notes

**Glossary additions.** The codebase glossary defines **Image** but not the three nouns this spec relies on: the **Image master** (the QOI blob at the address), the **Image address** (the content-derived cache key), and the **Derivative** (an on-demand re-render of a master at a requested size and wire format). They should be added alongside the `docs/lua-api.md` updates when this lands, because the spec reads badly without them.

**No issue tracker.** This repository keeps specs locally. These files are the published specs. No triage label is applied because there is no tracker to apply it to.

**1:1 edit unification.** When an `edit` resolves to the exact source dimensions, it collapses to the identity path before address derivation and lock serialization. This avoids duplicate blobs when one namespace uses `edit` (or `d.fs.read_image` dimensions) and another omits `edit`.

