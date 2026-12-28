use std::fs;
use std::path::Path;

use datamile_lock::lock_path;
use serde_json::json;
use tempfile::TempDir;

use super::{resolve_album_image, resolve_image};

fn write_lock(dir: &Path, media_type: &str, image_path: &Path) {
    let lock = json!({
        (media_type): {
            "id": "entity",
            "location": { "kind": "dir", "path": dir.to_string_lossy() },
            "images": {
                "main": [{
                    "address": "abc",
                    "width": 1,
                    "height": 1,
                    "source": {
                        "file": {
                            "path": image_path.to_string_lossy(),
                            "byte_size": 1,
                            "mtime": 1
                        }
                    }
                }]
            }
        }
    });
    fs::write(lock_path(dir, media_type), lock.to_string()).expect("write lock");
}

fn touch(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, b"x").expect("write file");
}

/// The lock image wins over candidate files sitting in the album directory.
#[test]
fn lock_image_wins_over_candidates() {
    let album = TempDir::new().expect("album dir");
    let image = album.path().join("art/main.png");
    write_lock(album.path(), "album", &image);
    touch(&image);
    touch(&album.path().join("cover.jpg"));

    assert_eq!(resolve_album_image(album.path()), Some(image));
}

/// An absolute lock path is used as-is instead of being joined to the album.
#[test]
fn absolute_lock_path_is_returned_unchanged() {
    let album = TempDir::new().expect("album dir");
    let outside = TempDir::new().expect("outside dir");
    let image = outside.path().join("art.png");
    touch(&image);
    write_lock(album.path(), "album", &image);

    assert_eq!(resolve_album_image(album.path()), Some(image));
}

/// A relative stored source path makes the Lock unreadable, so the resolver
/// falls back to candidate files in the album directory.
#[test]
fn relative_lock_path_is_not_joined_to_the_album() {
    let album = TempDir::new().expect("album dir");
    write_lock(album.path(), "album", Path::new("art/main.png"));
    touch(&album.path().join("art/main.png"));

    assert_eq!(resolve_album_image(album.path()), None);
}

/// A lock path whose file disappeared falls back to the probe list.
#[test]
fn missing_lock_target_falls_back_to_candidates() {
    let album = TempDir::new().expect("album dir");
    write_lock(album.path(), "album", &album.path().join("art/gone.png"));
    touch(&album.path().join("front.jpg"));

    assert_eq!(
        resolve_album_image(album.path()),
        Some(album.path().join("front.jpg"))
    );
}

/// Candidates are probed in the documented order, first match wins.
#[test]
fn candidates_are_probed_in_order() {
    let album = TempDir::new().expect("album dir");
    touch(&album.path().join("front.png"));
    touch(&album.path().join("folder.jpg"));
    touch(&album.path().join("cover.png"));

    assert_eq!(
        resolve_album_image(album.path()),
        Some(album.path().join("cover.png"))
    );
}

/// No lock and no candidate means no artwork, not a panic.
#[test]
fn missing_lock_and_candidates_returns_none() {
    let album = TempDir::new().expect("album dir");

    assert_eq!(resolve_album_image(album.path()), None);
}

/// The generic resolver reads `<media_type>.lock.json`, not the album one.
#[test]
fn generic_resolver_reads_its_own_media_type() {
    let movie = TempDir::new().expect("movie dir");
    let image = movie.path().join("poster.png");
    write_lock(movie.path(), "movie", &image);
    touch(&image);

    assert_eq!(resolve_image(movie.path(), "movie"), Some(image));
    assert_eq!(resolve_image(movie.path(), "album"), None);
}

/// A broken lock is a miss, so the album falls back to candidate files.
#[test]
fn invalid_lock_falls_back_to_candidates() {
    let album = TempDir::new().expect("album dir");
    fs::write(album.path().join("album.lock.json"), b"not json").expect("write lock");
    touch(&album.path().join("cover.jpg"));

    assert_eq!(
        resolve_album_image(album.path()),
        Some(album.path().join("cover.jpg"))
    );
}
