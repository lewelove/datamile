//! Theme output path and opener error handling.

use super::{canonical_output_path, open_with};

/// A missing output path fails canonicalization with the path named.
///
/// The failure this catches is a theme command that keeps an unresolved path
/// and reports success.
#[test]
fn missing_output_path_returns_an_error() {
    let root = tempfile::tempdir().expect("temp dir");
    let missing = root.path().join("missing/theme.toml");

    let error = canonical_output_path(&missing).expect_err("a missing path must fail");

    assert!(error.to_string().contains("missing/theme.toml"), "{error}");
}

/// A failing opener program returns an error.
///
/// The failure this catches is a theme command that reports success after the
/// opener process exits non-zero.
#[test]
fn failing_opener_returns_an_error() {
    let root = tempfile::tempdir().expect("temp dir");
    let output = root.path().join("theme.toml");
    std::fs::write(&output, "theme").expect("write output");

    let error = open_with("false", &output).expect_err("false must fail");

    assert!(error.to_string().contains("status"), "{error}");
}
