use std::io::{self, SeekFrom};

use image::DynamicImage;

use crate::calculate_metrics;
use crate::metrics::write_grayscale_png;

/// A solid image has zero chroma and a positive entropy size. This catches
/// metrics that read uninitialized pixels or skip the entropy output.
#[test]
fn measures_a_solid_image() {
    let image = DynamicImage::new_rgb8(2, 2);
    let result = calculate_metrics(&image).expect("metrics");

    assert_eq!(result.chroma, 0.0);
    assert!(result.entropy > 0);
}

/// The result serializes with the chroma and entropy keys in one JSON object.
/// This catches a renamed field or an output that adds prose around the data.
#[test]
fn serializes_chroma_and_entropy() {
    let image = DynamicImage::new_rgb8(2, 2);
    let result = calculate_metrics(&image).expect("metrics");
    let json = serde_json::to_string(&result).expect("serialize metrics");

    assert!(json.starts_with(r#"{"chroma":0.0,"entropy":"#));
    assert!(json.ends_with('}'));
}

struct FailingWriter;

impl std::io::Write for FailingWriter {
    fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("write refused"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for FailingWriter {
    fn seek(&mut self, _position: SeekFrom) -> io::Result<u64> {
        Err(io::Error::other("seek refused"))
    }
}

/// A PNG writer failure is returned instead of keeping the empty buffer size.
///
/// The failure this catches is an entropy calculation that ignores the PNG
/// write error.
#[test]
fn png_write_failure_is_returned() {
    let image = DynamicImage::new_rgb8(2, 2);
    let mut writer = FailingWriter;

    let error = write_grayscale_png(&image, &mut writer)
        .expect_err("a failing PNG writer must return an error");

    assert!(error.to_string().contains("grayscale PNG"), "{error}");
}
