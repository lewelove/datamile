use std::path::Path;

/// Case-insensitive membership test for a bare extension (`"flac"`).
#[must_use]
fn is_matching_extension<S: AsRef<str>>(ext: &str, candidates: &[S]) -> bool {
    candidates
        .iter()
        .any(|candidate| candidate.as_ref().eq_ignore_ascii_case(ext))
}

/// Whether the path's extension is one of `extensions`; paths without an
/// extension never match.
#[must_use]
pub fn has_extension<S: AsRef<str>>(path: &Path, extensions: &[S]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| is_matching_extension(ext, extensions))
}
