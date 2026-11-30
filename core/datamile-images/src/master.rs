use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};

use crate::codec::{
    FilterType, FitMode, MAX_IMAGE_DIMENSION, calculate_rendered_dimensions,
    filter_type_to_str, resize_image_exact, resize_image_fit, save_qoi_atomic,
};
use crate::error::ImageError;

/// Address length in base64 characters, keeping cache paths short.
const ADDRESS_CHARS: usize = 16;

/// Byte separating the unscoped fields in the address digest.
const ADDRESS_SEPARATOR: u8 = 0;

/// Address tag for a master that was not resized.
const IDENTITY_TAG: &[u8] = b"none";

/// Content-addressed location: `<cache_root>/images/<address>/master.qoi`.
const MASTER_DIR: &str = "images";
const MASTER_FILE: &str = "master.qoi";

/// Cache entry key for probe results read from an image source.
const IMAGE_READER_KEY: &str = "read_image";

#[derive(Debug, Clone, Copy)]
pub struct ImageSpec {
    pub fit_mode: FitMode,
    pub target_width: u32,
    pub target_height: u32,
    pub filter_type: FilterType,
}

/// The resize that produced a master, kept in the lock so the daemon can
/// rebuild the same bytes without the compile hook.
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
    /// Content digest of the source, kept internal so a warm recompile can
    /// reuse the address without decoding the image.
    pub source_hash: String,
    pub source_mtime: u64,
    pub source_byte_size: u64,
}

/// What a source image looks like, cached by `(canon_path, size, mtime)`.
///
/// Computing it reads the header only; a warm render reads this probe,
/// derives the address, and touches `master.qoi` only if it exists.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageSourceProbe {
    pub raw_hash: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub mtime: u64,
    pub byte_size: u64,
}

/// Single source of truth for where master and derivative images live on disk.
#[must_use]
pub fn master_dir(cache_root: &Path, address: &str) -> PathBuf {
    cache_root.join(MASTER_DIR).join(address)
}

#[must_use]
pub fn master_path(cache_root: &Path, address: &str) -> PathBuf {
    master_dir(cache_root, address).join(MASTER_FILE)
}

/// Blake3 over the canonical spec and source bytes, truncated to a short path
/// segment.
///
/// Canonical enum spellings keep `Lanczos` and `lanczos` from producing two
/// addresses for the same bytes. An absent spec hashes its own tag, so an
/// identity master never collides with a resized one.
#[must_use]
pub fn compute_image_address(
    spec: Option<&ImageSpec>,
    source_hash_bytes: &[u8],
) -> String {
    let mut hasher = blake3::Hasher::new();

    let Some(spec) = spec else {
        hasher.update(IDENTITY_TAG);
        hasher.update(&[ADDRESS_SEPARATOR]);
        hasher.update(source_hash_bytes);
        return short_address(&hasher);
    };

    hasher.update(spec.fit_mode.as_str().as_bytes());
    hasher.update(&[ADDRESS_SEPARATOR]);
    hasher.update(&spec.target_width.to_le_bytes());
    hasher.update(&spec.target_height.to_le_bytes());
    hasher.update(filter_type_to_str(spec.filter_type).as_bytes());
    hasher.update(&[ADDRESS_SEPARATOR]);
    hasher.update(source_hash_bytes);

    short_address(&hasher)
}

fn short_address(hasher: &blake3::Hasher) -> String {
    let digest = hasher.finalize();
    URL_SAFE_NO_PAD.encode(digest.as_bytes())[..ADDRESS_CHARS].to_string()
}

/// A spec that renders to the exact source size means the pixels must not be
/// touched, so it collapses to the identity path before hashing.
fn normalize_spec(spec: Option<&ImageSpec>, src_w: u32, src_h: u32) -> Option<ImageSpec> {
    let spec = spec?;

    let rendered = calculate_rendered_dimensions(
        src_w,
        src_h,
        spec.target_width,
        spec.target_height,
        spec.fit_mode,
    );

    if rendered == (src_w, src_h) {
        return None;
    }

    Some(*spec)
}

/// Renders the QOI master for `source_path` unless it already exists, and
/// describes the result for the caller's lock entry.
pub fn render_master_from_file(
    source_path: &Path,
    spec: Option<&ImageSpec>,
    cache_root: &Path,
) -> Result<RenderedMaster, ImageError> {
    render_master_cached(source_path, spec, cache_root)
}

/// Every failed read reports the path it came from.
fn source_read(path: &Path) -> impl FnOnce(std::io::Error) -> ImageError + '_ {
    move |source| ImageError::SourceRead {
        path: path.to_path_buf(),
        source,
    }
}

/// Every failed decode reports the path it came from.
fn decode_failure(path: &Path) -> impl FnOnce(image::ImageError) -> ImageError + '_ {
    move |source| ImageError::Decode {
        path: path.to_path_buf(),
        source,
    }
}

/// Reads the header only, so a file that is not an image is rejected before
/// its bytes are hashed or a cache entry is written.
fn probe_source(source_path: &Path) -> Result<ImageSourceProbe, ImageError> {
    let meta = fs::metadata(source_path)?;
    let file_meta = datamile_fs::file_meta(&meta)?;

    let reader = image::ImageReader::open(source_path)
        .map_err(source_read(source_path))?
        .with_guessed_format()
        .map_err(source_read(source_path))?;

    let guessed_format = reader.format();
    let (width, height) = reader
        .into_dimensions()
        .map_err(decode_failure(source_path))?;

    // A zero-sized header cannot address a usable master, so report it as the
    // dimension limit failure a caller of the decoder would expect.
    if width == 0 || height == 0 {
        return Err(ImageError::Decode {
            path: source_path.to_path_buf(),
            source: image::ImageError::Limits(image::error::LimitError::from_kind(
                image::error::LimitErrorKind::DimensionError,
            )),
        });
    }

    let format = guessed_format.map_or_else(
        || "unknown".to_string(),
        |format| format!("{format:?}").to_lowercase(),
    );

    Ok(ImageSourceProbe {
        raw_hash: hash_source_bytes(source_path)?,
        width,
        height,
        format,
        mtime: file_meta.mtime,
        byte_size: file_meta.byte_size,
    })
}

/// Streams the source through blake3 so a large file is never held in memory.
fn hash_source_bytes(source_path: &Path) -> Result<Vec<u8>, ImageError> {
    let mut file = fs::File::open(source_path).map_err(source_read(source_path))?;
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut file, &mut hasher).map_err(source_read(source_path))?;

    Ok(hasher.finalize().as_bytes().to_vec())
}

/// Cached header probe for one source path.
pub fn probe_image_cached(
    source_path: &Path,
    cache_root: &Path,
) -> Result<ImageSourceProbe, ImageError> {
    datamile_cache::read_or_compute_cached(
        source_path,
        cache_root,
        IMAGE_READER_KEY,
        probe_source,
    )
}

/// [`probe_image_cached`] for a path that is already canonical.
pub fn probe_image_cached_canonical(
    canon_path: &Path,
    cache_root: &Path,
) -> Result<ImageSourceProbe, ImageError> {
    datamile_cache::read_or_compute_cached_canonical(
        canon_path,
        cache_root,
        IMAGE_READER_KEY,
        probe_source,
    )
}

/// Renders the master, reusing a cached source probe so an unchanged image is
/// never decoded twice.
///
/// Warm path: probe from `objects/`, address derived from it, and
/// `master.qoi` already on disk means zero image work.
pub fn render_master_cached(
    source_path: &Path,
    spec: Option<&ImageSpec>,
    cache_root: &Path,
) -> Result<RenderedMaster, ImageError> {
    let probe = probe_image_cached(source_path, cache_root)?;
    let effective = normalize_spec(spec, probe.width, probe.height);

    let address = compute_image_address(effective.as_ref(), &probe.raw_hash);
    let (rendered_width, rendered_height) =
        effective
            .as_ref()
            .map_or((probe.width, probe.height), |spec| {
                calculate_rendered_dimensions(
                    probe.width,
                    probe.height,
                    spec.target_width,
                    spec.target_height,
                    spec.fit_mode,
                )
            });

    let target = master_path(cache_root, &address);
    if !target.exists() {
        write_master_qoi(source_path, &target, effective.as_ref())?;
    }

    Ok(RenderedMaster {
        address,
        rendered_width,
        rendered_height,
        edit: effective.map(|spec| RenderedEdit {
            fit: spec.fit_mode.as_str().to_string(),
            filter: filter_type_to_str(spec.filter_type).to_string(),
            target_width: spec.target_width,
            target_height: spec.target_height,
        }),
        source_width: probe.width,
        source_height: probe.height,
        source_format: probe.format,
        source_hash: datamile_fs::format_blake3_string(
            &probe.raw_hash.as_slice().try_into().unwrap_or([0; 32]),
        ),
        source_mtime: probe.mtime,
        source_byte_size: probe.byte_size,
    })
}

/// Decodes by content rather than extension, matching `probe_source`, so a
/// misnamed file renders the format it actually holds.
fn decode_source(source_path: &Path) -> Result<image::DynamicImage, ImageError> {
    image::ImageReader::open(source_path)
        .map_err(source_read(source_path))?
        .with_guessed_format()
        .map_err(source_read(source_path))?
        .decode()
        .map_err(decode_failure(source_path))
}

/// Writes the master QOI for `source_path`, either as an untouched copy or as
/// a resize. Shared by the compile and the daemon's lazy rebuild so both
/// produce identical bytes.
pub fn write_master_qoi(
    source_path: &Path,
    master_qoi_path: &Path,
    spec: Option<&ImageSpec>,
) -> Result<(), ImageError> {
    let img = decode_source(source_path)?;
    // The daemon rebuilds from the lock alone, so a 1:1 edit must write the
    // same identity bytes the compile wrote at that address.
    let Some(spec) = normalize_spec(spec, img.width(), img.height()) else {
        write_identity_qoi(img, master_qoi_path)?;
        return Ok(());
    };

    let resized = resize_image_fit(
        &img.into_rgb8(),
        spec.target_width,
        spec.target_height,
        spec.fit_mode,
        spec.filter_type,
    )
    .ok_or(ImageError::Resize {
        width: spec.target_width,
        height: spec.target_height,
    })?;

    save_qoi_atomic(
        master_qoi_path,
        resized.as_raw(),
        resized.width(),
        resized.height(),
    )?;
    Ok(())
}

/// Writes the master at a rendered size the lock already resolved.
///
/// The lock stores the rendered size, not the box that produced it, so a
/// rebuild cannot recompute the geometry. Crop keeps its aspect rule, which the
/// size already encodes; inside is a plain resize, which is the step the
/// compile ran after it resolved the box. Both paths resample the same source
/// to the same size, so the rebuilt bytes match the compiled bytes.
///
/// The size is clamped before it reaches a resampler, so a hand-edited lock
/// cannot ask for an oversized allocation.
pub fn write_master_at_size(
    source_path: &Path,
    master_qoi_path: &Path,
    fit_mode: FitMode,
    filter_type: FilterType,
    width: u32,
    height: u32,
) -> Result<(), ImageError> {
    let img = decode_source(source_path)?.into_rgb8();
    let width = width.clamp(1, MAX_IMAGE_DIMENSION);
    let height = height.clamp(1, MAX_IMAGE_DIMENSION);

    let rendered = match fit_mode {
        FitMode::Crop => {
            resize_image_fit(&img, width, height, FitMode::Crop, filter_type)
        }
        FitMode::Inside => resize_image_exact(&img, width, height, filter_type),
    }
    .ok_or(ImageError::Resize { width, height })?;

    save_qoi_atomic(
        master_qoi_path,
        rendered.as_raw(),
        rendered.width(),
        rendered.height(),
    )?;
    Ok(())
}

/// Copies the pixels at their source depth: four QOI channels when the source
/// has alpha, three otherwise.
fn write_identity_qoi(
    img: image::DynamicImage,
    master_qoi_path: &Path,
) -> Result<(), ImageError> {
    if img.color().has_alpha() {
        let rgba = img.into_rgba8();
        save_qoi_atomic(master_qoi_path, rgba.as_raw(), rgba.width(), rgba.height())?;
        return Ok(());
    }

    let rgb = img.into_rgb8();
    save_qoi_atomic(master_qoi_path, rgb.as_raw(), rgb.width(), rgb.height())?;
    Ok(())
}
