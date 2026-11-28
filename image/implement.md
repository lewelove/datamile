# Implementation Blueprint: Image Edit

## Prerequisites

- **Requires:** `specs/keyed-cache` (`#1` landed) so `read_or_compute_cached` supports reader key `"read_image"` under `"objects"`.
- Existing locks and `<cache_root>/images/` / `<cache_root>/objects/` contents are discarded manually; no legacy lock or cache compatibility code is included.

## 1. `datamile-images` Changes

### 1.1 Raw QOI Encoding (`core/datamile-images/src/codec.rs`)

Widen `save_qoi_atomic` from `&image::RgbImage` to raw pixel bytes + dimensions (its only caller in the workspace is `master.rs`):

```rust
pub fn save_qoi_atomic(
    path: &Path,
    raw: &[u8],
    width: u32,
    height: u32,
) -> std::io::Result<()> {
    let encoded = qoi::encode_to_vec(raw, width, height).map_err(std::io::Error::other)?;
    datamile_fs::write_atomic(path, &encoded)
}
```

### 1.2 Master Types, Probing, and Rendering (`core/datamile-images/src/master.rs`, `lib.rs`)

Add `RenderedEdit` and replace `fit`/`filter` on `RenderedMaster`:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RenderedEdit {
    pub fit: String,
    pub filter: String,
    pub target_width: u32,
    pub target_height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderedMaster {
    pub address: String,
    pub rendered_width: u32,
    pub rendered_height: u32,
    pub edit: Option<RenderedEdit>,
    pub source_width: u32,
    pub source_height: u32,
    pub source_format: String,
    pub source_hash: String,
    pub source_mtime: u64,
    pub source_byte_size: u64,
}
```

#### Header-First Probe (`probe_source` & `probe_image_cached`)

```rust
pub fn probe_image_cached(
    source_path: &Path,
    cache_root: &Path,
) -> Result<ImageSourceProbe, ImageError> {
    datamile_cache::read_or_compute_cached(
        source_path,
        cache_root,
        OBJECT_CACHE_NAMESPACE,
        IMAGE_READER_KEY,
        probe_source,
    )
}
```

Inside `probe_source(source_path: &Path) -> Result<ImageSourceProbe, ImageError>`:
1. `let meta = fs::metadata(source_path)?;` -> `datamile_fs::file_meta(&meta)?`.
2. Open `source_path` with `BufReader::new(File::open(source_path).map_err(|source| ImageError::SourceRead { ... })?)`.
3. Wrap in `image::ImageReader::new(reader).with_guessed_format().map_err(|source| ImageError::SourceRead { ... })?`.
4. Read `let guessed_format = reader.format();` and `let (width, height) = reader.into_dimensions().map_err(|source| ImageError::Decode { ... })?;`.
5. Reject `width == 0 || height == 0` as `ImageError::Decode` (using `image::error::LimitErrorKind::DimensionError`).
6. Format string: `guessed_format.map_or_else(|| "unknown".to_string(), |f| format!("{f:?}").to_lowercase())`.
7. Only after dimensions succeed, stream file bytes into `blake3::Hasher` (`std::io::copy(&mut File::open(source_path)?, &mut hasher)`) without decoding pixels -> `raw_hash = hasher.finalize().as_bytes().to_vec()`.

#### Optional Spec, 1:1 Unification, and Address Derivation

```rust
#[must_use]
pub fn compute_image_address(
    spec: Option<&ImageSpec>,
    source_hash_bytes: &[u8],
) -> String
```
- `Some(spec)`: hash `fit_mode.as_str()`, `\0`, `target_width.to_le_bytes()`, `target_height.to_le_bytes()`, `filter_type_to_str(filter_type)`, `\0`, `source_hash_bytes`.
- `None`: hash `b"none"`, `\0`, `source_hash_bytes`.

Helper `normalize_spec(spec: Option<&ImageSpec>, src_w: u32, src_h: u32) -> Option<ImageSpec>`:
- If `Some(s)` and `calculate_rendered_dimensions(src_w, src_h, s.target_width, s.target_height, s.fit_mode) == (src_w, src_h)`, return `None`.
- Otherwise return `spec.copied()`.

#### Public Render Entry Points

```rust
pub fn render_master_from_file(
    source_path: &Path,
    spec: Option<&ImageSpec>,
    cache_root: &Path,
) -> Result<RenderedMaster, ImageError>

pub fn render_master_cached(
    source_path: &Path,
    spec: Option<&ImageSpec>,
    cache_root: &Path,
) -> Result<RenderedMaster, ImageError>

pub fn write_master_qoi(
    source_path: &Path,
    master_qoi_path: &Path,
    spec: Option<&ImageSpec>,
) -> Result<(), ImageError>
```

Inside `render_master_cached`:
1. `let probe = probe_image_cached(source_path, cache_root)?;`
2. `let effective = normalize_spec(spec, probe.width, probe.height);`
3. `let address = compute_image_address(effective.as_ref(), &probe.raw_hash);`
4. Compute `(rendered_width, rendered_height)` from `effective.as_ref()` (falling back to `(probe.width, probe.height)` when `None`).
5. `let target = master_path(cache_root, &address);`
6. If `!target.exists()`, call `write_master_qoi(source_path, &target, effective.as_ref())?;`.
7. Populate `edit: effective.map(|s| RenderedEdit { ... })`.

Inside `write_master_qoi`:
1. Decode via content-based guessing (`image::ImageReader::open(source_path)?.with_guessed_format()?.decode()`), mapping errors to `SourceRead` / `Decode`.
2. When `spec` is `Some(s)`: `resize_image_fit(&img.into_rgb8(), ...)` -> `save_qoi_atomic(master_qoi_path, resized.as_raw(), resized.width(), resized.height())?`.
3. When `spec` is `None`:
   - If `img.color().has_alpha()` -> `let rgba = img.into_rgba8(); save_qoi_atomic(master_qoi_path, rgba.as_raw(), rgba.width(), rgba.height())?;`
   - Else -> `let rgb = img.into_rgb8(); save_qoi_atomic(master_qoi_path, rgb.as_raw(), rgb.width(), rgb.height())?;`

Export `RenderedEdit` and `probe_image_cached` from `core/datamile-images/src/lib.rs`.

## 2. `datamile-logic` Changes (`core/datamile-logic/src/engine.rs`, `lib.rs`)

```rust
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageEditMeta {
    pub fit: String,
    pub filter: String,
    pub target_width: u32,
    pub target_height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSpecMeta {
    pub edit: Option<ImageEditMeta>,
}
```

Re-export `ImageEditMeta` from `core/datamile-logic/src/lib.rs`.

## 3. `datamile-media` Changes

### 3.1 Compiler Validation & Lock Output (`core/datamile-media/src/compiler.rs`)

#### `process_images` & `parse_image_spec`

Remember `mlua` serializes empty Lua tables `{}` as `Value::Array([])`:

- **Namespace value:**
  - `Value::Array(arr)` if `arr.is_empty()` -> Lua `{}` (e.g. `{ sources = nil }`), emit 0 entries.
  - `Value::Array(arr)` non-empty -> iterate elements; each element must be `Value::Object` or empty `Value::Array([])` (skip empty `[]`, reject non-objects naming `image '{namespace}'`).
  - `Value::Object` -> single spec.
  - Any other JSON type -> `bail!("image '{namespace}': expected table")`.
- **Top-level spec object (`parse_image_spec`):**
  - Reject any key outside `"edit"` and `"sources"`:
    - `"fit"` or `"filter"` -> `bail!("image '{namespace}': top-level '{key}' must be moved inside 'edit'")`.
    - Anything else -> `bail!("image '{namespace}': unknown key '{key}'")`.
  - Validate `"edit"` when key `"edit"` is present (and not `Value::Null`):
    - `Value::Array(arr)` if `arr.is_empty()` or `Value::Object(map)` if `map.is_empty()` -> `bail!("image '{namespace}': 'edit' must not be empty")`.
    - Non-`Value::Object` -> `bail!("image '{namespace}': 'edit' must be a table")`.
    - Inside `edit`: reject any key outside `"fit"` and `"filter"`.
    - `"fit"` is required -> `parse_fit(edit_obj, namespace)?` (`[mode, 1..=4096, 1..=4096]`).
    - `"filter"` is optional -> if absent, `FilterType::CatmullRom`; if present, `as_str().and_then(parse_filter)` or `bail!("image '{namespace}': missing or unknown filter")`.
  - Validate `"sources"` (`parse_sources`):
    - Absent / `Null` -> `Ok(Vec::new())`.
    - `String(s)` -> `Ok(if s.is_empty() { Vec::new() } else { vec![s] })`.
    - `Array(items)` -> every item must be `Value::String` (non-empty strings collected; empty strings skipped; non-strings fail naming `image '{namespace}'`).
    - Anything else -> `bail!("image '{namespace}': 'sources' must be a string or list of strings")`.
  - Validate `"edit"` **before** short-circuiting on empty `sources`, so invalid `edit` fails even when `sources` is `nil`.

#### Rendering & Lock JSON Entry (`render_entries`)

- Call `render_master_cached(&canonical, spec.as_ref(), cache_root)`:
  - `Err(ImageError::Decode { .. } | ImageError::SourceRead { .. }) => continue`
  - `Err(error)` -> `log::error!("image '{namespace}' ({}): {error}", canonical.display()); return Err(error).with_context(|| format!("image '{namespace}' ({})", canonical.display()));`
- Emit JSON entry:
  ```json
  {
    "address": "...",
    "width": 1080,
    "height": 1080,
    "edit": {
      "fit": "crop",
      "filter": "catmullrom",
      "width": 1080,
      "height": 1080
    },
    "source": {
      "file": {
        "path": "cover.jpg",
        "mtime": 1700000000,
        "byte_size": 1048576
      }
    }
  }
  ```
  When `master.edit` is `None`, `"edit"` is omitted from the entry (consistent with `strip_empty_values`).

### 3.2 Lock Ingestion (`core/datamile-media/src/ingest.rs`)

In `parse_images`, construct `ImageSpecMeta`:
- If `let Some(edit_val) = entry.get("edit")`:
  ```rust
  Some(ImageEditMeta {
      fit: edit_val.get("fit").and_then(Value::as_str).unwrap_or("inside").to_string(),
      filter: edit_val.get("filter").and_then(Value::as_str).unwrap_or("catmullrom").to_string(),
      target_width: dimension(edit_val, "width"),
      target_height: dimension(edit_val, "height"),
  })
  ```
- Otherwise `edit: None`.

### 3.3 `d.fs.read_image` Injection (`core/datamile-media/src/lua_bridge.rs`)

Register `"read_image"` inside `register_native_helpers` via `runtime.register_fs_function("read_image", ...)`:

1. Fetch `EngineContext` (`lua.app_data_ref::<EngineContext>()`).
2. If `path_str` is `None` or `raw.trim().is_empty()`, return `Ok(Value::Nil)`.
3. Expand via `datamile_fs::expand_path(&raw)`.
4. Call `ctx.record_dependency(&path)?` **before** checking `is_file()` or probing, so `CompileGuard` still rejects `*.lock.json` paths and external images enter `ExternalIndex`.
5. If `!path.is_file()`, return `Ok(Value::Nil)`.
6. Call `read_with_entity_memo(lua, "read_image", &path, |probe_path| ...)`:
   - `Ok(probe)` -> `Ok(json!({ "width": probe.width, "height": probe.height, "format": probe.format }))`.
   - `Err(ImageError::Decode { .. } | ImageError::SourceRead { .. })` -> `Ok(Value::Null)` (returns `nil` to Lua, memoizes `nil` in RAM for the current entity, writes nothing to disk cache).
   - `Err(ImageError::Io(io_err))` if `io_err.kind() == ErrorKind::NotFound` -> `Ok(Value::Null)`.
   - Any other error -> `Err(err.into())`.

## 4. `datamile-server` Changes (`core/datamile-server/src/api/images.rs`)

In `ensure_master_image`:

```rust
let spec = lookup.spec.edit.as_ref().map(|edit| ImageSpec {
    fit_mode: parse_fit_mode(&edit.fit).unwrap_or(FitMode::Inside),
    target_width: edit.target_width,
    target_height: edit.target_height,
    filter_type: parse_filter(&edit.filter).unwrap_or(FilterType::CatmullRom),
});
```

Pass `spec.as_ref()` to `write_master_qoi(&original_path, &blob_path_clone, spec.as_ref())`. Derivative endpoints (`GET /api/images/{file}`, `POST /api/images/cache`) require no changes: `query.size == None` already uses `m_dimension` directly even when `m_dimension > 4096`, and `decode_qoi_to_rgb` decodes both 3- and 4-channel QOI masters.

## 5. Documentation & Glossary

- `GLOSSARY.md`: define **Image master**, **Image address**, and **Derivative**.
- `docs/lua-api.md`: document `d.fs.read_image(path)` under §3.1 (injected by `datamile-media`), update `image` syntax (`edit = { fit, filter? }`) in §4.1 and §4.3, and update the lock JSON example in §5.

