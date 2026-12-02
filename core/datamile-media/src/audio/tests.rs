use super::sanitize_key;

/// Tag keys collapse punctuation, whitespace and uppercase into `snake_case`.
#[test]
fn sanitize_key_normalizes_tag_names() {
    assert_eq!(sanitize_key("Album Artist"), "album_artist");
    assert_eq!(sanitize_key("TPE1"), "tpe1");
    assert_eq!(
        sanitize_key("  --MusicBrainz Release Group ID--  "),
        "musicbrainz_release_group_id"
    );
}
