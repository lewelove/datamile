# `datamile-images`

Image probing, resizing, QOI masters, and derivative encoding. The crate depends
on `datamile-cache` for the probe cache and `datamile-fs` for the atomic write.
It knows no entity, no lock, and no media type.

## Limits and enums

```rust
pub const MAX_IMAGE_DIMENSION: u32 = 4096;

pub enum FitMode {
    Crop,
    Inside,
}

pub enum ImageWireFormat {
    Qoi,
    Bmp,
    Png,
    Jpg,
}
```

- `MAX_IMAGE_DIMENSION` is the hard upper bound for derivative edges and
  rendered masters, except `FitMode::Crop` uses the requested target dimensions
  unchanged. A larger non-crop request is clamped to it.
- `FitMode::Crop` fills the target box and cuts the overflow. `FitMode::Inside`
  fits the source inside the box and keeps its aspect ratio.
- `ImageWireFormat::mime_type()` returns the HTTP type: `image/x-qoi`,
  `image/bmp`, `image/png`, or `image/jpeg`.

`FilterType` is re-exported from the `fast_image_resize` crate. It is the
resampling filter a caller passes to the render calls.

## Parsers

```rust
pub fn parse_fit_mode(mode: &str) -> Option<FitMode>;
pub fn parse_filter(algo: &str) -> Option<FilterType>;
pub fn parse_wire_format(s: &str) -> Option<ImageWireFormat>;
```

All three ignore case and return `None` for an unknown word, so the caller
decides what an unknown word means.

| Parser | Accepted words |
| --- | --- |
| `parse_fit_mode` | `crop`, `inside` |
| `parse_filter` | `box`, `bilinear`, `catmullrom`, `gaussian`, `hamming`, `lanczos`, `mitchell` |
| `parse_wire_format` | `qoi`, `bmp`, `png`, `jpg`, `jpeg` |

`lanczos` maps to the Lanczos3 filter. A filter that the enum holds but this
list does not name, such as a nearest-neighbour filter, cannot be selected from
text.

## Where a master lives

```rust
pub fn master_dir(cache_root: &Path, address: &str) -> PathBuf;
pub fn master_path(cache_root: &Path, address: &str) -> PathBuf;
```

`master_dir` returns `<cache_root>/images/<address>`. `master_path` returns
`<cache_root>/images/<address>/master.qoi`. These two calls are the only place
the layout is written down.

### The address

The address is a blake3 digest over the canonical spec and the source bytes,
encoded as base64url without padding and cut to 16 characters. The spec covers
the fit mode, the target size, and the filter name.

- Two spellings of one filter, such as `Lanczos` and `lanczos`, produce one
  address.
- A master with no resize hashes its own tag, so an identity master never
  collides with a resized one.
- A spec that renders to the exact source size is treated as no resize.

## Probing a source

```rust
pub struct ImageSourceProbe {
    pub raw_hash: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub mtime: u64,
    pub byte_size: u64,
}

pub fn probe_image_cached_canonical(
    canon_path: &Path,
    cache_root: &Path,
) -> Result<ImageSourceProbe, ImageError>;
```

The probe reads the image header only, so a file that is not an image is
rejected before its bytes are hashed or a cache entry is written.

- `raw_hash` is blake3 over the whole file, streamed, so a large file is never
  held in memory.
- `format` is the lowercased format name, or `"unknown"` when the header does
  not name one.
- `mtime` and `byte_size` come from the file metadata.
- A zero width or height fails with `ImageError::Decode`.

The probe is cached under the `read_image` reader key, keyed by the file stamp,
so a warm call does no file work.

## Rendering a master

```rust
pub struct ImageSpec {
    pub fit_mode: FitMode,
    pub target_width: u32,
    pub target_height: u32,
    pub filter_type: FilterType,
}

pub struct RenderedEdit {
    pub fit: String,
    pub filter: String,
    pub target_width: u32,
    pub target_height: u32,
}

pub struct RenderedMaster {
    pub address: String,
    pub rendered_width: u32,
    pub rendered_height: u32,
    pub edit: Option<RenderedEdit>,
    pub source_width: u32,
    pub source_height: u32,
    pub source_format: String,
    pub source_mtime: u64,
    pub source_byte_size: u64,
}
```

```rust
pub fn render_master_cached(
    source_path: &Path,
    spec: Option<&ImageSpec>,
    cache_root: &Path,
) -> Result<RenderedMaster, ImageError>;
```

Renders the master and returns the facts the lock records.

The call has a warm path. It probes the source from the cache, derives the
address from the probe, and when `master.qoi` already exists it does no image
work at all.

- `edit` is `None` for an untouched copy and `Some` for a resize.
- `rendered_width` and `rendered_height` are the size of the stored pixels, not
  the requested box.
- `source_*` fields describe the file the master was rendered from.

### `write_master_qoi`

```rust
pub fn write_master_qoi(
    source_path: &Path,
    master_qoi_path: &Path,
    spec: Option<&ImageSpec>,
) -> Result<(), ImageError>;
```

Writes the master from the source, either as an untouched copy or as a resize.
The compile and the daemon's lazy rebuild both call it, so both produce the same
bytes for the same address.

An untouched copy keeps the source depth: four QOI channels when the source has
alpha, three otherwise.

### `write_master_at_size`

```rust
pub fn write_master_at_size(
    source_path: &Path,
    master_qoi_path: &Path,
    fit_mode: FitMode,
    filter_type: FilterType,
    width: u32,
    height: u32,
) -> Result<(), ImageError>;
```

Writes the master at a size the lock already resolved. A lock stores the
rendered size, not the box that produced it, so a rebuild cannot recompute the
geometry.

- `Crop` keeps the aspect rule that the stored size encodes.
- `Inside` is a plain resize, which is the step the compile ran after it
  resolved the box.
- The size is clamped to `1..=MAX_IMAGE_DIMENSION` before it reaches a
  resampler, so a hand-edited lock cannot ask for an oversized allocation.

## Derivatives

```rust
pub fn read_master_dimension(master_path: &Path) -> Result<u32, ImageError>;

pub fn derivative_filename(
    resolved_size: u32,
    master_dim: u32,
    filter: FilterType,
    quality: u8,
    wire_format: ImageWireFormat,
) -> String;

pub fn render_derivative_from_master(
    master_path: &Path,
    size: u32,
    master_dim: u32,
    filter: FilterType,
    wire_format: ImageWireFormat,
    quality: u8,
) -> Result<Vec<u8>, ImageError>;
```

`read_master_dimension` reads the QOI header and returns its longer edge. It
reads 14 bytes, not the pixels.

`derivative_filename` builds the cache name
`s{size}[_{filter}][_q{quality}].{ext}`:

- The filter suffix is left out when the requested size equals the master size,
  because no resize happens.
- The quality suffix appears only for `Jpg`.

`render_derivative_from_master` reads the master, resizes when the requested
size differs from the master size, and encodes the result. A derivative is
served to a client and never written to a lock.

## `ImageError`

| Variant | When |
| --- | --- |
| `Io(std::io::Error)` | a read or write failed |
| `SourceRead { path, source }` | the source file is not readable |
| `Decode { path, source }` | the source is not a readable image |
| `QoiFormat { path }` | the master is not valid QOI |
| `Resize { width, height }` | the resampler refused the request |
| `Encode { format }` | the encoder refused the request |

A failed read or decode reports the path it came from, so one bad file in a
library names itself.
