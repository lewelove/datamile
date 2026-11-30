use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use image::{GrayAlphaImage, GrayImage, RgbImage, RgbaImage};

use crate::{
    FilterType, FitMode, ImageError, ImageSpec, ImageWireFormat,
    calculate_rendered_dimensions, compute_image_address, derivative_filename,
    master_path, parse_filter, probe_image_cached, probe_image_cached_canonical,
    read_master_dimension, render_derivative_from_master, render_master_cached,
    render_master_from_file, write_master_at_size, write_master_qoi,
};

/// Every cached reader result lives under `<cache_root>/objects`.
const OBJECTS_DIR: &str = "objects";

/// A 64x32 gradient source: a 2:1 aspect ratio that makes `Inside` scaling
/// visible.
fn write_source(dir: &Path, name: &str) -> PathBuf {
    write_sized_source(dir, name, 64, 32)
}

/// A gradient PNG of the given size, for geometry tests.
fn write_sized_source(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    let img = RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([
            u8::try_from(x % 256).unwrap(),
            u8::try_from(y % 256).unwrap(),
            0x40,
        ])
    });
    let path = dir.join(name);
    img.save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

/// A 40x20 RGBA source whose alpha varies between transparent and opaque.
fn rgba_source() -> RgbaImage {
    RgbaImage::from_fn(40, 20, |x, y| {
        image::Rgba([
            u8::try_from(x).unwrap(),
            u8::try_from(y).unwrap(),
            0x40,
            if x % 2 == 0 { 0 } else { 255 },
        ])
    })
}

fn inside_spec() -> ImageSpec {
    ImageSpec {
        fit_mode: FitMode::Inside,
        target_width: 32,
        target_height: 32,
        filter_type: FilterType::CatmullRom,
    }
}

fn decode_master(cache_root: &Path, address: &str) -> (qoi::Header, Vec<u8>) {
    let bytes = fs::read(master_path(cache_root, address)).unwrap();
    qoi::decode_to_vec(&bytes).unwrap()
}

fn identity_master(source: &Path, cache_root: &Path) -> (qoi::Header, Vec<u8>) {
    let master = render_master_cached(source, None, cache_root).unwrap();
    decode_master(cache_root, &master.address)
}

fn object_cache_entries(cache_root: &Path) -> usize {
    fs::read_dir(cache_root.join(OBJECTS_DIR)).map_or(0, Iterator::count)
}

/// The address is stable for identical input and changes with every scoped
/// field. Identity never shares an address with a resize.
#[test]
fn compute_image_address_is_deterministic_and_field_sensitive() {
    let hash = [7u8; 32];
    let spec = ImageSpec {
        fit_mode: FitMode::Crop,
        target_width: 100,
        target_height: 50,
        filter_type: FilterType::Lanczos3,
    };
    let base = compute_image_address(Some(&spec), &hash);

    assert_eq!(base.len(), 16);
    assert_eq!(base, compute_image_address(Some(&spec), &hash));
    assert_ne!(base, compute_image_address(None, &hash));

    let changed = [
        ImageSpec {
            fit_mode: FitMode::Inside,
            ..spec
        },
        ImageSpec {
            target_width: 101,
            ..spec
        },
        ImageSpec {
            filter_type: FilterType::Box,
            ..spec
        },
    ];
    for other in changed {
        assert_ne!(base, compute_image_address(Some(&other), &hash));
    }
    assert_ne!(base, compute_image_address(Some(&spec), &[8u8; 32]));
}

/// An omitted `filter` defaults to `catmullrom`, so both spellings resolve to
/// one address. The defaulting itself lives in the parser; this pins the
/// resolved filter spelling that reaches the hash.
#[test]
fn compute_image_address_hashes_the_default_filter() {
    let hash = [7u8; 32];
    let defaulted = ImageSpec {
        filter_type: parse_filter("catmullrom").unwrap(),
        ..inside_spec()
    };

    assert_eq!(
        compute_image_address(Some(&defaulted), &hash),
        compute_image_address(Some(&inside_spec()), &hash)
    );
}

/// `Crop` fills the target box; `Inside` keeps the source aspect ratio.
#[test]
fn calculate_rendered_dimensions_follows_the_fit_mode() {
    assert_eq!(
        calculate_rendered_dimensions(1600, 900, 400, 400, FitMode::Crop),
        (400, 400)
    );
    assert_eq!(
        calculate_rendered_dimensions(1600, 900, 400, 400, FitMode::Inside),
        (400, 225)
    );
}

/// An identity master keeps the source size, alpha channel and exact pixels.
#[test]
fn identity_master_of_rgba_source_keeps_four_channels() {
    let dir = tempfile::tempdir().unwrap();
    let source_img = rgba_source();
    let source = dir.path().join("cover.png");
    source_img
        .save_with_format(&source, image::ImageFormat::Png)
        .unwrap();
    let cache_root = dir.path().join("cache");

    let master = render_master_cached(&source, None, &cache_root).unwrap();

    assert_eq!((master.rendered_width, master.rendered_height), (40, 20));
    assert_eq!((master.source_width, master.source_height), (40, 20));
    assert!(master.edit.is_none());

    let (header, decoded) = decode_master(&cache_root, &master.address);
    assert_eq!(header.channels, qoi::Channels::Rgba);
    assert_eq!((header.width, header.height), (40, 20));
    assert_eq!(decoded, source_img.into_raw());
}

/// Sources without alpha become three-channel QOI; grayscale with alpha keeps
/// four channels.
#[test]
fn identity_master_records_the_source_channel_count() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");

    let rgb = dir.path().join("rgb.png");
    RgbImage::from_fn(8, 6, |x, y| {
        image::Rgb([u8::try_from(x).unwrap(), u8::try_from(y).unwrap(), 0x40])
    })
    .save_with_format(&rgb, image::ImageFormat::Png)
    .unwrap();
    assert_eq!(
        identity_master(&rgb, &cache_root).0.channels,
        qoi::Channels::Rgb
    );

    let gray = dir.path().join("gray.png");
    GrayImage::from_fn(8, 6, |x, _| image::Luma([u8::try_from(x).unwrap()]))
        .save_with_format(&gray, image::ImageFormat::Png)
        .unwrap();
    assert_eq!(
        identity_master(&gray, &cache_root).0.channels,
        qoi::Channels::Rgb
    );

    let gray_alpha = dir.path().join("gray-alpha.png");
    GrayAlphaImage::from_fn(8, 6, |x, _| image::LumaA([u8::try_from(x).unwrap(), 128]))
        .save_with_format(&gray_alpha, image::ImageFormat::Png)
        .unwrap();
    assert_eq!(
        identity_master(&gray_alpha, &cache_root).0.channels,
        qoi::Channels::Rgba
    );
}

/// A 1:1 edit unifies with the identity master: same address, same pixels, no
/// `edit` recorded, so no resampling happens.
#[test]
fn one_to_one_edit_collapses_to_the_identity_address() {
    let dir = tempfile::tempdir().unwrap();
    let source_img = rgba_source();
    let source = dir.path().join("cover.png");
    source_img
        .save_with_format(&source, image::ImageFormat::Png)
        .unwrap();
    let cache_root = dir.path().join("cache");

    let identity = render_master_cached(&source, None, &cache_root).unwrap();
    let expected_pixels = source_img.into_raw();
    let neutral = ImageSpec {
        fit_mode: FitMode::Inside,
        target_width: 40,
        target_height: 20,
        filter_type: FilterType::Lanczos3,
    };
    let collapsed = render_master_cached(&source, Some(&neutral), &cache_root).unwrap();

    assert_eq!(collapsed.address, identity.address);
    assert!(collapsed.edit.is_none());
    assert_eq!(
        decode_master(&cache_root, &identity.address).1,
        expected_pixels
    );

    // The daemon rebuilds with `Some(spec)` straight into the identity address,
    // so that path must skip the resize too.
    let master = master_path(&cache_root, &identity.address);
    fs::remove_file(&master).unwrap();
    write_master_qoi(&source, &master, Some(&neutral)).unwrap();

    let (header, rebuilt_pixels) = decode_master(&cache_root, &identity.address);
    assert_eq!(header.channels, qoi::Channels::Rgba);
    assert_eq!(rebuilt_pixels, expected_pixels);
}

/// An identity master may exceed the rendering dimension limit; derivatives
/// still resolve from it, both at the master edge and at a capped size.
#[test]
fn identity_master_allows_sources_larger_than_the_dimension_limit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("scan.png");
    RgbImage::from_fn(5000, 10, |_, _| image::Rgb([9, 9, 9]))
        .save_with_format(&source, image::ImageFormat::Png)
        .unwrap();
    let cache_root = dir.path().join("cache");

    let master = render_master_cached(&source, None, &cache_root).unwrap();
    assert_eq!((master.rendered_width, master.rendered_height), (5000, 10));

    let master_file = master_path(&cache_root, &master.address);
    let master_dim = read_master_dimension(&master_file).unwrap();
    assert_eq!(master_dim, 5000);

    let render = |size: u32, wire_format| {
        render_derivative_from_master(
            &master_file,
            size,
            master_dim,
            FilterType::CatmullRom,
            wire_format,
            80,
        )
    };
    assert!(render(master_dim, ImageWireFormat::Qoi).is_ok());
    assert!(render(4096, ImageWireFormat::Png).is_ok());
}

/// A warm identity render writes nothing, and a deleted master is rebuilt
/// byte-identically by the lazy fallback.
#[test]
fn identity_render_is_idempotent_and_rebuilds_byte_identically() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "cover.png");
    let cache_root = dir.path().join("cache");

    let first = render_master_cached(&source, None, &cache_root).unwrap();
    let master = master_path(&cache_root, &first.address);
    let original_bytes = fs::read(&master).unwrap();
    let original_inode = fs::metadata(&master).unwrap().ino();

    let second = render_master_cached(&source, None, &cache_root).unwrap();
    assert_eq!(second.address, first.address);
    assert_eq!(
        fs::metadata(&master).unwrap().ino(),
        original_inode,
        "a warm render leaves the master in place"
    );

    fs::remove_file(&master).unwrap();
    write_master_qoi(&source, &master, None).unwrap();
    assert_eq!(
        fs::read(&master).unwrap(),
        original_bytes,
        "the lazy rebuild matches the compile output"
    );
}

/// A rebuild from the rendered size writes the compile bytes, for both fit
/// modes: crop keeps its aspect rule, inside is a plain resize.
#[test]
fn rebuild_at_the_rendered_size_matches_the_compile() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "source.png");
    let cache_root = dir.path().join("cache");

    for fit_mode in [FitMode::Crop, FitMode::Inside] {
        let spec = ImageSpec {
            fit_mode,
            target_width: 32,
            target_height: 32,
            filter_type: FilterType::Lanczos3,
        };
        let master = render_master_cached(&source, Some(&spec), &cache_root).unwrap();
        let compiled = fs::read(master_path(&cache_root, &master.address)).unwrap();

        let rebuilt = dir
            .path()
            .join(format!("rebuilt-{}.qoi", fit_mode.as_str()));
        write_master_at_size(
            &source,
            &rebuilt,
            fit_mode,
            spec.filter_type,
            master.rendered_width,
            master.rendered_height,
        )
        .unwrap();

        assert_eq!(
            fs::read(&rebuilt).unwrap(),
            compiled,
            "{fit_mode:?} rebuild matches the compile"
        );
    }
}

/// Aspect ratios where rounding moves the limiting axis, so the rendered size
/// does not resolve back to itself.
const AWKWARD_SOURCES: [(u32, u32); 10] = [
    (1, 3),
    (3, 1),
    (2, 5),
    (5, 2),
    (3, 7),
    (7, 3),
    (10, 3),
    (3, 10),
    (16, 9),
    (9, 16),
];

const AWKWARD_TARGETS: [(u32, u32); 4] = [(4, 4), (3, 5), (5, 3), (2, 2)];

/// Replaying a rendered size as a new box drifts, which is exactly why the
/// rebuild renders straight to the stored size. This pins the numbers that
/// motivate `write_master_at_size`; it does not ask `Inside` to be idempotent.
#[test]
fn replayed_inside_boxes_drift() {
    assert_eq!(
        calculate_rendered_dimensions(10, 3, 4, 4, FitMode::Inside),
        (4, 1)
    );
    assert_eq!(
        calculate_rendered_dimensions(10, 3, 4, 1, FitMode::Inside),
        (3, 1),
        "the rendered size shrinks when replayed as a box"
    );
    assert_eq!(
        calculate_rendered_dimensions(3, 10, 10, 4, FitMode::Inside),
        (1, 4)
    );
    assert_eq!(
        calculate_rendered_dimensions(3, 10, 1, 4, FitMode::Inside),
        (1, 3),
        "the same drift mirrored"
    );
}

/// Every awkward aspect ratio and both fit modes rebuild to the compiled
/// bytes, including the collapsed 1:1 edits that take the identity path.
#[test]
fn rebuild_matches_the_compile_for_awkward_aspect_ratios() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let mut drifting = 0;

    for (src_w, src_h) in AWKWARD_SOURCES {
        let name = format!("source-{src_w}x{src_h}.png");
        let source = write_sized_source(dir.path(), &name, src_w, src_h);

        for (target_w, target_h) in AWKWARD_TARGETS {
            for fit_mode in [FitMode::Crop, FitMode::Inside] {
                let spec = ImageSpec {
                    fit_mode,
                    target_width: target_w,
                    target_height: target_h,
                    filter_type: FilterType::Lanczos3,
                };
                let master =
                    render_master_cached(&source, Some(&spec), &cache_root).unwrap();
                let compiled =
                    fs::read(master_path(&cache_root, &master.address)).unwrap();

                let replayed = calculate_rendered_dimensions(
                    src_w,
                    src_h,
                    master.rendered_width,
                    master.rendered_height,
                    fit_mode,
                );
                if replayed != (master.rendered_width, master.rendered_height) {
                    drifting += 1;
                }

                // Mirror the daemon: a collapsed edit rebuilds as an identity
                // copy, everything else renders at the stored size.
                let rebuilt = dir.path().join(format!(
                    "rebuilt-{src_w}x{src_h}-{target_w}x{target_h}-{}.qoi",
                    fit_mode.as_str()
                ));
                if master.edit.is_some() {
                    write_master_at_size(
                        &source,
                        &rebuilt,
                        fit_mode,
                        spec.filter_type,
                        master.rendered_width,
                        master.rendered_height,
                    )
                    .unwrap();
                } else {
                    write_master_qoi(&source, &rebuilt, None).unwrap();
                }

                assert_eq!(
                    fs::read(&rebuilt).unwrap(),
                    compiled,
                    "{src_w}x{src_h} -> {target_w}x{target_h} {fit_mode:?} rebuild matches"
                );
            }
        }
    }

    assert!(
        drifting > 0,
        "the grid must contain sizes the old replay would have drifted on"
    );
}

/// A size the lock should never hold is clamped before it reaches a resampler,
/// so a hand-edited lock cannot ask for an oversized allocation.
#[test]
fn rebuild_clamps_an_impossible_size() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_sized_source(dir.path(), "source.png", 4, 4);

    for fit_mode in [FitMode::Crop, FitMode::Inside] {
        let master = dir
            .path()
            .join(format!("clamped-{}.qoi", fit_mode.as_str()));
        write_master_at_size(&source, &master, fit_mode, FilterType::Box, 0, 0)
            .expect("a zero size is clamped, not fatal");
        assert_eq!(
            crate::read_qoi_dimensions(&fs::read(&master).unwrap()),
            Some((1, 1)),
            "{fit_mode:?} renders one pixel instead of failing or allocating"
        );
    }
}

/// A master rendered from disk can be probed and encoded into every wire
/// format, with filenames matching the cache contract.
#[test]
fn master_and_derivative_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "source.png");
    let cache_root = dir.path().join("cache");

    let master =
        render_master_from_file(&source, Some(&inside_spec()), &cache_root).unwrap();

    assert_eq!(master.rendered_width, 32);
    assert_eq!(master.rendered_height, 16);
    assert_eq!(master.source_width, 64);
    assert_eq!(master.source_height, 32);
    assert_eq!(master.source_format, "png");

    let edit = master
        .edit
        .as_ref()
        .expect("a resized master records its edit");
    assert_eq!(edit.fit, "inside");
    assert_eq!(edit.filter, "catmullrom");
    assert_eq!((edit.target_width, edit.target_height), (32, 32));

    let master_file = master_path(&cache_root, &master.address);
    assert!(master_file.exists());
    assert_eq!(read_master_dimension(&master_file).unwrap(), 32);

    assert_eq!(
        derivative_filename(16, 32, FilterType::CatmullRom, 80, ImageWireFormat::Png),
        "s16_catmullrom.png"
    );
    assert_eq!(
        derivative_filename(32, 32, FilterType::CatmullRom, 80, ImageWireFormat::Jpg),
        "s32_q80.jpg"
    );

    let expected_magic: [(ImageWireFormat, &[u8]); 4] = [
        (ImageWireFormat::Qoi, b"qoif"),
        (ImageWireFormat::Bmp, b"BM"),
        (ImageWireFormat::Png, b"\x89PNG"),
        (ImageWireFormat::Jpg, b"\xff\xd8"),
    ];

    for (wire_format, magic) in expected_magic {
        let bytes = render_derivative_from_master(
            &master_file,
            16,
            32,
            FilterType::CatmullRom,
            wire_format,
            80,
        )
        .unwrap();

        assert!(
            bytes.starts_with(magic),
            "{wire_format:?} derivative has the wrong signature"
        );
    }
}

/// Re-rendering the same source and spec reuses the existing master.
#[test]
fn render_master_from_file_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "source.png");
    let cache_root = dir.path().join("cache");
    let spec = inside_spec();

    let first = render_master_from_file(&source, Some(&spec), &cache_root).unwrap();
    let second = render_master_from_file(&source, Some(&spec), &cache_root).unwrap();

    assert_eq!(first.address, second.address);
}

/// A warm probe plus an existing master means the address is stable, and a
/// missing master is rebuilt from the same source without changing it.
#[test]
fn cached_render_reuses_probe_and_rebuilds_missing_master() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "cover.png");
    let spec = inside_spec();

    let first = render_master_cached(&source, Some(&spec), dir.path()).unwrap();
    let master = master_path(dir.path(), &first.address);
    assert!(master.exists(), "first render writes the master");

    let second = render_master_cached(&source, Some(&spec), dir.path()).unwrap();
    assert_eq!(first.address, second.address);
    assert_eq!(first.source_width, second.source_width);

    std::fs::remove_file(&master).unwrap();
    let third = render_master_cached(&source, Some(&spec), dir.path()).unwrap();
    assert_eq!(first.address, third.address);
    assert!(master.exists(), "missing master is rebuilt");
}

/// Probing reads the header only: a truncated PNG still reports its
/// dimensions, while a full decode fails.
#[test]
fn probe_image_cached_skips_pixel_decoding() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "cover.png");
    let bytes = fs::read(&source).unwrap();
    let truncated = dir.path().join("truncated.png");
    fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    assert!(
        image::load_from_memory(&fs::read(&truncated).unwrap()).is_err(),
        "the fixture must not decode"
    );

    let cache_root = dir.path().join("cache");
    let probe = probe_image_cached(&truncated, &cache_root).unwrap();

    assert_eq!((probe.width, probe.height), (64, 32));
    assert_eq!(probe.format, "png");
    assert_eq!(object_cache_entries(&cache_root), 1);
}

/// The plain and canonical entry points share the `read_image` cache slot.
#[test]
fn probe_image_cached_canonical_reuses_the_read_image_entry() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_source(dir.path(), "cover.png");
    let canon = source.canonicalize().unwrap();
    let cache_root = dir.path().join("cache");

    let first = probe_image_cached(&source, &cache_root).unwrap();
    let second = probe_image_cached_canonical(&canon, &cache_root).unwrap();

    assert_eq!(first.width, second.width);
    assert_eq!(first.raw_hash, second.raw_hash);
    assert_eq!(object_cache_entries(&cache_root), 1);
}

/// A text file is rejected at the header check and leaves no cache entry.
#[test]
fn probe_image_cached_rejects_non_images_without_caching() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("notes.txt");
    fs::write(&source, "not an image").unwrap();
    let cache_root = dir.path().join("cache");

    let error = probe_image_cached(&source, &cache_root).unwrap_err();

    assert!(matches!(error, ImageError::Decode { .. }), "got {error:?}");
    assert_eq!(object_cache_entries(&cache_root), 0);
}

/// A zero-dimension header is rejected and nothing is cached.
#[test]
fn probe_image_cached_rejects_zero_dimension_headers() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("empty.ppm");
    fs::write(&source, "P6\n0 0\n255\n").unwrap();
    let cache_root = dir.path().join("cache");

    let error = probe_image_cached(&source, &cache_root).unwrap_err();

    assert!(matches!(error, ImageError::Decode { .. }), "got {error:?}");
    assert_eq!(object_cache_entries(&cache_root), 0);
}

/// Content, not the extension, decides the format for probing and rendering.
#[test]
fn probe_and_render_follow_the_content_not_the_extension() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("cover.png");
    let img = rgba_source();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80)
        .encode_image(&image::DynamicImage::ImageRgba8(img))
        .unwrap();
    fs::write(&source, &bytes).unwrap();
    let cache_root = dir.path().join("cache");

    let probe = probe_image_cached(&source, &cache_root).unwrap();
    assert_eq!(probe.format, "jpeg");
    assert_eq!((probe.width, probe.height), (40, 20));

    let master = render_master_cached(&source, None, &cache_root).unwrap();
    assert_eq!((master.rendered_width, master.rendered_height), (40, 20));
}
