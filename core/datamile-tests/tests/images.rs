//! Image serving against a real daemon: resized and identity masters, a cold
//! cache rebuilt from a surviving owner, and the prewarm request guard.

use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, media};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// First two bytes of every BMP file.
const BMP_MAGIC: [u8; 2] = *b"BM";

/// Byte offset of the signed image width in a BMP header.
const BMP_WIDTH_OFFSET: usize = 18;

/// The first image address of one namespace in a compiled lock.
fn address(lock: &Value, media_type: &str, namespace: &str) -> String {
    lock[media_type]["images"][namespace][0]["address"]
        .as_str()
        .expect("image address")
        .to_string()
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

/// A prewarm request renders the named derivative and stores it in the cache,
/// so a later `GET` finds the file instead of rendering again.
#[tokio::test]
async fn cache_request_writes_the_derivative_file() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    let response = server
        .post_json(
            "/api/images/cache",
            &json!({
                "addresses": [address],
                "format": "bmp",
                "size": 8,
                "filter": "lanczos",
            }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    let derivative = env
        .cache()
        .join("images")
        .join(&address)
        .join("s8_lanczos.bmp");

    server
        .wait_until(Duration::from_secs(10), || async { derivative.is_file() })
        .await?;

    let bytes = std::fs::read(&derivative)?;
    assert_eq!(&bytes[..2], &BMP_MAGIC, "the derivative is a BMP");
    assert_eq!(
        i32::from_le_bytes(
            bytes[BMP_WIDTH_OFFSET..BMP_WIDTH_OFFSET + 4]
                .try_into()
                .expect("four width bytes")
        ),
        8
    );

    server.shutdown().await
}

/// The prewarm route refuses a bad `size`, `filter`, `quality` or `format`
/// with `400 Bad Request` instead of starting a batch that cannot finish.
#[tokio::test]
async fn cache_request_rejects_invalid_parameters() -> Result<()> {
    let env = TestEnv::new("images")?;
    add_images(&env)?;
    let mut server = TestServer::start(&env).await?;

    let lock = env.read_lock("A", "album")?;
    let address = address(&lock, "album", "main");

    let invalid_requests = [
        json!({ "addresses": [address], "format": "bmp", "size": 0, "filter": "lanczos" }),
        json!({ "addresses": [address], "format": "bmp", "size": 4097, "filter": "lanczos" }),
        json!({ "addresses": [address], "format": "bmp", "size": 8, "filter": "nearest" }),
        json!({ "addresses": [address], "format": "jpg", "size": 8, "filter": "lanczos", "quality": 0 }),
        json!({ "addresses": [address], "format": "jpg", "size": 8, "filter": "lanczos", "quality": 101 }),
        json!({ "addresses": [address], "format": "gif", "size": 8, "filter": "lanczos" }),
    ];

    for request in invalid_requests {
        let response = server.post_json("/api/images/cache", &request).await?;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "request {request} must be rejected"
        );
    }

    server.shutdown().await
}

/// The serve route applies the same `size`, `filter` and `quality` bounds as
/// the prewarm route, so one bad query answers `400 Bad Request`.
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

const ALBUMS: u8 = 16;

/// Shutdown stops queued prewarm addresses instead of waiting for the batch.
///
/// The failure this catches is a batch that keeps rendering after the daemon
/// stops, so teardown drags on and the cache fills with work nobody asked for.
#[tokio::test]
async fn cache_batch_stops_on_shutdown() -> Result<()> {
    let env = TestEnv::new("images")?;

    for index in 0..ALBUMS {
        let dir = format!("library/A{index}");
        env.write(
            &format!("{dir}/album.toml"),
            &format!("album = \"A{index}\"\n"),
        )?;
        env.copy_image("rgb_8x8.png", &format!("{dir}/cover.png"))?;

        // Bytes after the PNG end chunk are not part of the image, so the
        // decoder still reads the same pixels. They do change the source hash,
        // which gives every album its own image address and a long queue.
        let cover = env.path(&format!("{dir}/cover.png"));
        let mut bytes = std::fs::read(&cover)?;
        bytes.push(index);
        std::fs::write(&cover, &bytes)?;
    }

    let mut server = TestServer::start(&env).await?;

    let mut addresses = Vec::new();
    for index in 0..ALBUMS {
        let lock = env.read_lock(&format!("A{index}"), "album")?;
        addresses.push(address(&lock, "album", "main"));
    }

    let derivative = |address: &str| {
        env.cache()
            .join("images")
            .join(address)
            .join("s512_lanczos.png")
    };

    let response = server
        .post_json(
            "/api/images/cache",
            &json!({
                "addresses": addresses,
                "format": "png",
                "size": 512,
                "filter": "lanczos",
            }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::ACCEPTED);

    // Wait until the batch writes its first file, so more addresses are still
    // queued when the stop request arrives.
    server
        .wait_until(Duration::from_secs(10), || async {
            addresses
                .iter()
                .any(|address| derivative(address).is_file())
        })
        .await?;

    tokio::time::timeout(Duration::from_secs(10), server.shutdown())
        .await
        .expect("shutdown must not wait for the whole batch")?;

    // A render that was already running finishes and writes its file. Count
    // until no new file appears for a while, so a slow render still counts.
    let settle = Duration::from_secs(1);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut written = 0;
    let mut unchanged_since = tokio::time::Instant::now();

    while tokio::time::Instant::now() < deadline {
        let current = addresses
            .iter()
            .filter(|address| derivative(address).is_file())
            .count();

        if current != written {
            written = current;
            unchanged_since = tokio::time::Instant::now();
        } else if unchanged_since.elapsed() >= settle {
            break;
        }

        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert!(
        written < addresses.len(),
        "queued addresses must stop starting on shutdown, but all {} derivatives were written",
        addresses.len()
    );

    Ok(())
}
