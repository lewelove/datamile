//! Image serving against a real daemon: resized and identity masters, a cold
//! cache rebuilt from a surviving owner, and the prewarm request guard.

use std::path::Path;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// The first image address of one namespace in a compiled lock.
fn address(lock: &Value, media_type: &str, namespace: &str) -> String {
    lock[media_type]["images"][namespace][0]["address"]
        .as_str()
        .expect("image address")
        .to_string()
}

/// QOI header fields: width, height, channel count.
fn qoi_header(path: &Path) -> (u32, u32, u8) {
    let bytes = std::fs::read(path).expect("master bytes");
    assert_eq!(&bytes[..4], b"qoif", "not a QOI file");
    let width = u32::from_be_bytes(bytes[4..8].try_into().expect("width"));
    let height = u32::from_be_bytes(bytes[8..12].try_into().expect("height"));
    (width, height, bytes[12])
}

/// Adds one album with all three image sources the fixture asks for.
fn add_images(env: &TestEnv) -> Result<()> {
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.copy_image("rgba_8x8.png", "library/A/identity.png")?;
    env.copy_image("wide_10x3.png", "library/A/wide.png")?;
    Ok(())
}

/// A resized master is built on the first request and served.
#[tokio::test]
async fn serves_a_resized_image_and_builds_the_master() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    let response = server.get(&format!("/api/images/{address}.png")).await?;
    assert_eq!(response.status(), StatusCode::OK);

    let master = env.cache().join("images").join(&address).join("master.qoi");
    assert_eq!(qoi_header(&master), (16, 16, 3));

    server.shutdown().await
}

/// An image without an edit keeps the source size and its alpha channel.
#[tokio::test]
async fn identity_master_keeps_alpha() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "identity");

    let response = server.get(&format!("/api/images/{address}.png")).await?;
    assert_eq!(response.status(), StatusCode::OK);

    let master = env.cache().join("images").join(&address).join("master.qoi");
    assert_eq!(qoi_header(&master), (8, 8, 4), "the alpha channel survives");

    server.shutdown().await
}

/// An `inside` edit fits a non-square source into the box without cropping.
#[tokio::test]
async fn inside_edit_fits_a_non_square_source() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "wide");

    let response = server.get(&format!("/api/images/{address}.png")).await?;
    assert_eq!(response.status(), StatusCode::OK);

    let master = env.cache().join("images").join(&address).join("master.qoi");
    let (width, height, _) = qoi_header(&master);
    assert_eq!(width, 5);
    assert!(height <= 5, "height {height} must fit the box");

    server.shutdown().await
}

/// A wiped cache is rebuilt from the next owner whose source still exists.
#[tokio::test]
async fn cold_cache_rebuilds_from_a_surviving_owner() -> Result<()> {
    let env = TestEnv::new("images")?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.write("library/B/book.toml", "title = \"B\"\n")?;
    env.copy_image("rgb_8x8.png", "library/B/cover.png")?;
    let mut server = TestServer::start(&env).await?;

    let album = env.read_lock("A", "album")?;
    let book = env.read_lock("B", "book")?;
    let album_address = address(&album, "album", "main");
    let book_address = address(&book, "book", "main");
    assert_eq!(
        album_address, book_address,
        "identical bytes and edit share one address"
    );

    // The album owner disappears; the book owner keeps the same bytes.
    std::fs::remove_dir_all(env.cache().join("images"))?;
    env.remove("library/A/cover.png")?;

    let response = server
        .get(&format!("/api/images/{album_address}.png"))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let master = env
        .cache()
        .join("images")
        .join(&album_address)
        .join("master.qoi");
    assert_eq!(qoi_header(&master), (16, 16, 3));

    server.shutdown().await
}

/// A prewarm request with no name and no address is a bad request.
#[tokio::test]
async fn cache_request_requires_a_target() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let response = server
        .post_json(
            "/api/images/cache",
            &json!({ "format": "bmp", "size": 200, "filter": "lanczos" }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    server.shutdown().await
}
