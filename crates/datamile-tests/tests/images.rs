//! Image serving against a real daemon: resized and identity masters, a cold
//! cache rebuilt from a surviving owner, and the `GET`/`HEAD` derivative cache
//! contract.

use std::path::{Path, PathBuf};

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, media};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, ETAG};
use serde_json::Value;

/// First two bytes of every BMP file.
const BMP_MAGIC: [u8; 2] = *b"BM";

/// Byte offset of the signed image width in a BMP header.
const BMP_WIDTH_OFFSET: usize = 18;

/// The width the BMP at `bytes` declares in its header.
fn bmp_width(bytes: &[u8]) -> i32 {
    i32::from_le_bytes(
        bytes[BMP_WIDTH_OFFSET..BMP_WIDTH_OFFSET + 4]
            .try_into()
            .expect("four width bytes"),
    )
}

/// The first image address of one namespace in a compiled lock.
fn address(lock: &Value, media_type: &str, namespace: &str) -> String {
    lock[media_type]["images"][namespace][0]["address"]
        .as_str()
        .expect("image address")
        .to_string()
}

/// The derivative file one request would cache, whether or not it exists.
fn derivative(env: &TestEnv, address: &str, filename: &str) -> PathBuf {
    env.cache().join("images").join(address).join(filename)
}

/// Adds one album with all three image sources the fixture asks for.
fn add_images(env: &TestEnv) -> Result<()> {
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.copy_image("rgba_8x8.png", "library/A/identity.png")?;
    env.copy_image("wide_10x3.png", "library/A/wide.png")?;
    Ok(())
}

/// Reads one derivative file, failing with its path when it is missing.
fn read_derivative(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path)
        .map_err(|error| anyhow::anyhow!("read {}: {error}", path.display()))
}

/// A corrupt Lock edit returns `500` and names the bad field.
/// This catches a silent default that renders with the wrong settings.
#[tokio::test]
async fn corrupt_lock_edit_values_return_500_and_name_the_field() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;
    let original = env.read_lock("A", "album")?;
    let address = address(&original, "album", "main");
    let lock_path = env.path("library/A/album.lock.json");
    let lock_text = std::fs::read_to_string(&lock_path)?;
    let modified = std::fs::metadata(&lock_path)?.modified()?;
    std::fs::remove_dir_all(env.cache().join("images"))?;
    server.shutdown().await?;

    for (field, before, after) in [
        ("fit", "\"crop\"", "\"xxxx\""),
        ("filter", "\"lanczos\"", "\"bogusxx\""),
    ] {
        assert!(lock_text.contains(before), "the lock names {before}");
        std::fs::write(&lock_path, lock_text.replacen(before, after, 1))?;
        let file = std::fs::OpenOptions::new().write(true).open(&lock_path)?;
        file.set_times(std::fs::FileTimes::new().set_modified(modified))?;

        let mut server = TestServer::start(&env).await?;
        let response = server.get(&format!("/api/images/{address}.png")).await?;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body: Value = response.json().await?;
        let error = body["error"].as_str().unwrap_or("");
        assert!(
            error.contains(field),
            "the error must name the corrupt '{field}' field: {body}"
        );
        server.shutdown().await?;
    }

    Ok(())
}

/// A master write failure returns `500` instead of a missing image.
/// This catches a cache error that is reported as `404`.
#[tokio::test]
async fn master_write_failure_returns_500() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;
    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    let master_dir = env.cache().join("images").join(&address);
    std::fs::remove_dir_all(env.cache().join("images"))?;
    std::fs::create_dir_all(&master_dir)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&master_dir, std::fs::Permissions::from_mode(0o500))?;
    }

    let response = server.get(&format!("/api/images/{address}.png")).await?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&master_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

    server.shutdown().await
}

/// A missing image source still returns `404`.
/// This catches a server error that hides a real missing file.
#[tokio::test]
async fn missing_image_source_returns_404() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;
    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    std::fs::remove_dir_all(env.cache().join("images"))?;
    env.remove("library/A/cover.png")?;

    let response = server.get(&format!("/api/images/{address}.png")).await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    server.shutdown().await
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
    let header = media::qoi_header(&master)?;
    assert_eq!((header.width, header.height, header.channels), (16, 16, 3));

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
    let header = media::qoi_header(&master)?;
    assert_eq!(
        (header.width, header.height, header.channels),
        (8, 8, 4),
        "the alpha channel survives"
    );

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
    let header = media::qoi_header(&master)?;
    assert_eq!(header.width, 5);
    assert!(
        header.height <= 5,
        "height {} must fit the box",
        header.height
    );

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
    let header = media::qoi_header(&master)?;
    assert_eq!((header.width, header.height, header.channels), (16, 16, 3));

    server.shutdown().await
}

/// The serve route refuses a bad `size`, `filter`, `quality` or `format` with
/// `400 Bad Request`.
///
/// `size=16` equals the master edge of this album image, and the unknown
/// filter must still be refused there instead of ignored.
#[tokio::test]
async fn serve_request_rejects_invalid_parameters() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    for (format, query) in [
        ("png", "size=0"),
        ("png", "size=4097"),
        ("png", "size=16&filter=nearest"),
        ("jpg", "quality=0"),
        ("jpg", "quality=101"),
        ("gif", ""),
    ] {
        let response = server
            .get(&format!("/api/images/{address}.{format}?{query}"))
            .await?;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "query '{query}' must be rejected"
        );
    }

    server.shutdown().await
}

/// A `cache` value that is not a boolean is a bad request on both methods.
///
/// Axum's `bool` query parsing accepts `true`, `false` and an absent value. Any
/// other text must fail before the daemon renders or writes anything.
#[tokio::test]
async fn invalid_cache_flag_is_rejected() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = format!("/api/images/{address}.bmp?size=8&cache=yes");

    assert_eq!(server.get(&target).await?.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        server.head(&target).await?.status(),
        StatusCode::BAD_REQUEST
    );

    server.shutdown().await
}

/// A `GET` without `cache` renders the derivative in memory and leaves no file
/// on disk.
///
/// The default and `cache=false` must behave the same. Writing the file anyway
/// would fill the disk with one copy per viewport size a client asks for.
#[tokio::test]
async fn plain_get_writes_no_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");

    for query in ["", "&cache=false"] {
        let response = server
            .get(&format!("/api/images/{address}.bmp?size=8{query}"))
            .await?;
        assert_eq!(response.status(), StatusCode::OK);

        let bytes = response.bytes().await?;
        assert_eq!(&bytes[..2], &BMP_MAGIC, "the answer is a BMP");
        assert_eq!(bmp_width(&bytes), 8);
        assert!(
            !target.is_file(),
            "query '{query}' must not write a derivative"
        );
    }

    server.shutdown().await
}

/// A `GET` without `cache` still serves a warm derivative from disk.
///
/// The warm file is replaced by a marker that no render can produce, so the
/// marker coming back proves the answer was read from disk instead of rendered
/// again.
#[tokio::test]
async fn plain_get_serves_a_warm_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");

    let response = server
        .get(&format!("/api/images/{address}.bmp?size=8&cache=true"))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(target.is_file(), "cache=true must warm the file");

    std::fs::write(&target, b"warm")?;

    let response = server
        .get(&format!("/api/images/{address}.bmp?size=8"))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.bytes().await?.as_ref(),
        b"warm",
        "the warm file is served as it is"
    );

    server.shutdown().await
}

/// `GET ?cache=true` renders the derivative and writes it to disk.
///
/// The answer and the file must carry the same bytes, so a later request can be
/// served straight from disk.
#[tokio::test]
async fn cached_get_writes_the_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");

    let response = server
        .get(&format!("/api/images/{address}.bmp?size=8&cache=true"))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let answer = response.bytes().await?;
    assert_eq!(&answer[..2], &BMP_MAGIC, "the answer is a BMP");
    assert_eq!(bmp_width(&answer), 8);

    let written = read_derivative(&target)?;
    assert_eq!(written, answer, "the file holds the bytes that were served");

    server.shutdown().await
}

/// `HEAD ?cache=true` writes the derivative and sends headers only.
///
/// The failure this catches is a `HEAD` that either sends image bytes over the
/// wire or skips the write, which would leave the cache cold.
#[tokio::test]
async fn head_with_cache_writes_the_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");

    let response = server
        .head(&format!("/api/images/{address}.bmp?size=8&cache=true"))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[CONTENT_TYPE],
        "image/bmp",
        "the answer names the format"
    );
    assert_eq!(response.headers()[ETAG], "\"s8_catmullrom.bmp\"");
    assert!(response.bytes().await?.is_empty(), "HEAD sends no bytes");

    let written = read_derivative(&target)?;
    assert_eq!(bmp_width(&written), 8, "the file holds the derivative");

    server.shutdown().await
}

/// `HEAD` without `cache` answers headers, writes nothing and never renders.
///
/// A `HEAD` is an existence and `ETag` probe: a client that only wants to know
/// whether the image is there must not pay for a render or a cache file.
#[tokio::test]
async fn head_without_cache_writes_no_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");

    for query in ["", "&cache=false"] {
        let response = server
            .head(&format!("/api/images/{address}.bmp?size=8{query}"))
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[CONTENT_TYPE], "image/bmp");
        assert_eq!(response.headers()[ETAG], "\"s8_catmullrom.bmp\"");
        assert!(response.bytes().await?.is_empty(), "HEAD sends no bytes");
        assert!(
            !target.is_file(),
            "query '{query}' must not write a derivative"
        );
    }

    server.shutdown().await
}

/// A `HEAD` answers `304` on a matching `ETag` and `404` for an unknown
/// address, and writes nothing in either case.
///
/// The failure this catches is a probe that renders a derivative, or one that
/// answers `200` when the client already holds the bytes.
#[tokio::test]
async fn head_reports_not_modified_and_not_found() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    let response = server
        .client()
        .head(server.url(&format!("/api/images/{address}.bmp?size=8")))
        .header("If-None-Match", "\"s8_catmullrom.bmp\"")
        .send()
        .await?;
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);

    let response = server.head("/api/images/notanaddress.bmp?size=8").await?;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    assert!(
        !derivative(&env, &address, "s8_catmullrom.bmp").is_file(),
        "a probe must not write a derivative"
    );

    server.shutdown().await
}

/// Concurrent `cache=true` requests for one derivative share a single render.
///
/// Every caller must get the image back, and the file left on disk must be one
/// complete BMP. The failure this catches is two renders writing the same file
/// at once, which leaves a truncated or interleaved file behind.
#[tokio::test]
async fn concurrent_cache_requests_leave_one_valid_derivative() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");
    let target = derivative(&env, &address, "s8_catmullrom.bmp");
    let path = format!("/api/images/{address}.bmp?size=8&cache=true");

    let (first, second, third, fourth) = tokio::join!(
        server.get(&path),
        server.get(&path),
        server.head(&path),
        server.get(&path),
    );

    assert_eq!(first?.status(), StatusCode::OK);
    assert_eq!(second?.status(), StatusCode::OK);
    assert_eq!(third?.status(), StatusCode::OK);
    assert_eq!(fourth?.status(), StatusCode::OK);

    let written = read_derivative(&target)?;
    assert_eq!(&written[..2], &BMP_MAGIC, "the file is one complete BMP");
    assert_eq!(bmp_width(&written), 8);

    server.shutdown().await
}

/// The old batch prewarm route is gone, so a client cannot start a sweep.
#[tokio::test]
async fn cache_route_is_gone() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let response = server
        .post_json(
            "/api/images/cache",
            &serde_json::json!({ "format": "bmp", "size": 200, "filter": "lanczos" }),
        )
        .await?;
    assert_eq!(
        response.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "the path now belongs to the image route, which has no POST"
    );

    server.shutdown().await
}
