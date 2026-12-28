use image::DynamicImage;

use crate::calculate_metrics;

/// A solid image has zero chroma and a positive entropy size. This catches
/// metrics that read uninitialized pixels or skip the entropy output.
#[test]
fn measures_a_solid_image() {
    let image = DynamicImage::new_rgb8(2, 2);
    let result = calculate_metrics(&image);

    assert_eq!(result.chroma, 0.0);
    assert!(result.entropy > 0);
}

/// The result serializes with the chroma and entropy keys in one JSON object.
/// This catches a renamed field or an output that adds prose around the data.
#[test]
fn serializes_chroma_and_entropy() {
    let image = DynamicImage::new_rgb8(2, 2);
    let result = calculate_metrics(&image);
    let json = serde_json::to_string(&result).expect("serialize metrics");

    assert!(json.starts_with(r#"{"chroma":0.0,"entropy":"#));
    assert!(json.ends_with('}'));
}
