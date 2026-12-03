//! Image compilation and the `d.fs.read_image` reader, driven through the
//! public `preview_root` and update entrypoints.
//!
//! Every source is a checked-in fixture, so the tests need no image encoder.

use std::path::{Path, PathBuf};

use anyhow::Result;
use datamile_media::{ForceMode, LogSink};
use datamile_tests::{TestEnv, media};
use serde_json::{Value, json};

/// An album root with a real cover and a config whose image hooks are `decls`.
fn image_run(decls: &str) -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }} }})
        local album = d.media.root("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        {decls}
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    Ok(env)
}

/// The compiled lock of the run's single album.
fn album_lock(env: &TestEnv) -> Result<Value> {
    media::preview_lock(env, "album", &env.library().join("A"))
}

/// One namespace of the compiled album images.
fn compiled_image(env: &TestEnv, namespace: &str) -> Result<Value> {
    let lock = album_lock(env)?;
    Ok(lock["album"]["images"][namespace][0].clone())
}

/// The QOI master the lock entry points at.
fn cached_master(cache: &Path, image: &Value) -> PathBuf {
    let address = image["address"].as_str().expect("address");
    datamile_images::master_path(cache, address)
}

/// QOI header fields: width, height, channel count.
fn qoi_header(path: &Path) -> (u32, u32, u8) {
    let bytes = std::fs::read(path).expect("master bytes");
    assert_eq!(&bytes[..4], b"qoif", "not a QOI file");
    let width = u32::from_be_bytes(bytes[4..8].try_into().expect("width"));
    let height = u32::from_be_bytes(bytes[8..12].try_into().expect("height"));
    (width, height, bytes[12])
}

/// Number of cached probe files under `<cache_root>/objects/`.
fn object_count(cache: &Path) -> usize {
    std::fs::read_dir(cache.join("objects")).map_or(0, std::iter::Iterator::count)
}

/// Runs one Lua expression and returns its value as JSON.
fn lua_json(env: &TestEnv, code: &str) -> Result<Value> {
    let engine = media::engine(env)?;
    let value: mlua::Value = engine.runtime.lua.load(code).eval().expect("lua");
    engine.runtime.from_value(value)
}

/// An image with no `edit` copies the source pixels and leaves the lock entry
/// without an `edit` key.
#[test]
fn image_without_edit_copies_the_source() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function() return { sources = "cover.png" } end)"#,
    )?;
    let image = compiled_image(&env, "main")?;

    assert_eq!(image["width"], json!(8));
    assert_eq!(image["height"], json!(8));
    assert!(image.get("edit").is_none(), "identity entry has no edit");

    let (width, height, channels) = qoi_header(&cached_master(env.cache(), &image));
    assert_eq!((width, height, channels), (8, 8, 3), "RGB source stays RGB");

    Ok(())
}

/// A resizing `edit` writes its fields back into the lock, with an explicit
/// filter or the defaulted one.
#[test]
fn image_edit_resizes_and_records_the_filter() -> Result<()> {
    let explicit = image_run(
        r#"album.image("main", function()
            return { edit = { fit = { "crop", 4, 4 }, filter = "lanczos" }, sources = "cover.png" }
        end)"#,
    )?;
    let image = compiled_image(&explicit, "main")?;
    assert_eq!(
        (image["width"].clone(), image["height"].clone()),
        (json!(4), json!(4))
    );
    assert_eq!(image["edit"], json!({ "fit": "crop", "filter": "lanczos" }));
    assert_eq!(
        qoi_header(&cached_master(explicit.cache(), &image)),
        (4, 4, 3)
    );

    let defaulted = image_run(
        r#"album.image("main", function()
            return { edit = { fit = { "inside", 4, 4 } }, sources = "cover.png" }
        end)"#,
    )?;
    let image = compiled_image(&defaulted, "main")?;
    assert_eq!(image["edit"]["filter"], json!("catmullrom"));

    Ok(())
}

/// A 1:1 edit collapses onto the identity address, so no second blob is stored
/// and the lock entry carries no `edit`.
#[test]
fn image_edit_matching_the_source_collapses_to_identity() -> Result<()> {
    let env = image_run(
        r#"
        album.image("raw", function() return { sources = "cover.png" } end)
        album.image("same", function()
            return { edit = { fit = { "inside", 8, 8 } }, sources = "cover.png" }
        end)
        "#,
    )?;
    let lock = album_lock(&env)?;
    let raw = &lock["album"]["images"]["raw"][0];
    let same = &lock["album"]["images"]["same"][0];

    assert_eq!(raw["address"], same["address"]);
    assert!(same.get("edit").is_none());

    Ok(())
}

/// The lock keeps only `fit` and `filter`; its rendered size is all a rebuild
/// needs, and rendering straight to that size matches the compiled bytes.
#[test]
fn ingest_keeps_the_rendered_size_for_a_rebuild() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function()
            return { edit = { fit = { "inside", 4, 4 } }, sources = "cover.png" }
        end)"#,
    )?;
    let source = env.library().join("A/cover.png");
    env.copy_image("wide_10x3.png", "library/A/cover.png")?;

    let engine = media::media_engine(&env)?;
    datamile_media::update::run_local(
        &engine.shared(),
        None,
        None,
        ForceMode::Force,
        None,
        &LogSink,
    )?;

    let lock = datamile_lock::LockFile::read(&env.library().join("A"), "album")?;
    let entry = lock
        .entity
        .images
        .get("main")
        .and_then(|entries| entries.first())
        .expect("main image");
    let edit = entry.edit.as_ref().expect("edit");
    assert_eq!(
        (edit.fit.as_str(), edit.filter.as_str()),
        ("inside", "catmullrom")
    );
    assert_eq!(
        (entry.width, entry.height),
        (4, 1),
        "the entry size is the rendered size"
    );

    let compiled_bytes =
        std::fs::read(datamile_images::master_path(env.cache(), &entry.address))?;
    assert_eq!(
        qoi_header(&datamile_images::master_path(env.cache(), &entry.address)),
        (4, 1, 3)
    );

    let rebuilt = env.cache().join("rebuild.qoi");
    datamile_images::write_master_at_size(
        &source,
        &rebuilt,
        datamile_images::FitMode::Inside,
        datamile_images::FilterType::CatmullRom,
        entry.width,
        entry.height,
    )?;
    assert_eq!(
        std::fs::read(&rebuilt)?,
        compiled_bytes,
        "the rebuild matches the compiled master"
    );

    Ok(())
}

/// An image hook on a child node compiles into that node's images, proving the
/// image pass walks below the root.
#[test]
fn child_node_images_compile_into_the_node() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }} }})
        local art = d.media.node("art", {{
            select = function(ctx)
                return d.fs.files(ctx.path, {{ ext = "png", paths_only = true }})
            end,
        }})
        art.image("main", function() return {{ sources = "cover.png" }} end)

        local album = d.media.root("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
            nodes = {{ "art" }},
        }})
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;

    let lock = album_lock(&env)?;
    let image = &lock["album"]["nodes"]["art"][0]["images"]["main"][0];

    assert!(
        image["address"]
            .as_str()
            .is_some_and(|address| address.len() == 16),
        "the node image compiled: {image}"
    );
    assert_eq!(image["source"]["file"]["path"], json!("cover.png"));
    assert!(
        lock["album"].get("images").is_none(),
        "the root has no image of its own"
    );

    Ok(())
}

/// `d.fs.read_image` reports the header of a real image and stores the probe
/// in `objects/`, which a master render of the same file then reuses.
#[test]
fn read_image_returns_the_header_and_reuses_the_probe_cache() -> Result<()> {
    let env = image_run("")?;
    let cover = env.library().join("A/cover.png");

    let info = lua_json(
        &env,
        &format!("return d.fs.read_image('{}')", cover.display()),
    )?;
    assert_eq!(info["width"], json!(8));
    assert_eq!(info["height"], json!(8));
    assert_eq!(info["format"], json!("png"));

    let alias = lua_json(
        &env,
        &format!("return datamile.fs.read_image('{}')", cover.display()),
    )?;
    assert_eq!(alias["width"], json!(8));
    assert_eq!(object_count(env.cache()), 1, "one probe file");

    datamile_images::render_master_cached(&cover, None, env.cache())?;
    assert_eq!(
        object_count(env.cache()),
        1,
        "the render reuses the cached probe"
    );

    env.copy_image("photo_16x12.jpg", "library/A/photo.jpg")?;
    let photo = env.library().join("A/photo.jpg");
    let jpeg = lua_json(
        &env,
        &format!("return d.fs.read_image('{}')", photo.display()),
    )?;
    assert_eq!(jpeg["width"], json!(16));
    assert_eq!(jpeg["height"], json!(12));
    assert_eq!(jpeg["format"], json!("jpeg"));

    Ok(())
}

/// A hook can read the source header and pick the edit from it: a small source
/// copies as identity, a large one resizes.
#[test]
fn image_hook_can_branch_on_the_source_size() -> Result<()> {
    let env = image_run(
        r#"
        album.image("small", function(ctx)
            local info = d.fs.read_image(ctx.path .. "/cover.png")
            if info and info.width <= 8 then
                return { sources = "cover.png" }
            end
            return { edit = { fit = { "crop", 4, 4 } }, sources = "cover.png" }
        end)
        album.image("large", function(ctx)
            local info = d.fs.read_image(ctx.path .. "/large.png")
            if info and info.width <= 8 then
                return { sources = "large.png" }
            end
            return { edit = { fit = { "crop", 4, 4 } }, sources = "large.png" }
        end)
        "#,
    )?;
    env.copy_image("wide_10x3.png", "library/A/large.png")?;

    let lock = album_lock(&env)?;
    let small = &lock["album"]["images"]["small"][0];
    let large = &lock["album"]["images"]["large"][0];

    assert_eq!(
        (small["width"].clone(), small["height"].clone()),
        (json!(8), json!(8)),
        "small source keeps its size"
    );
    assert!(small.get("edit").is_none(), "small source is identity");

    assert_eq!(
        (large["width"].clone(), large["height"].clone()),
        (json!(4), json!(4)),
        "large source is resized"
    );
    assert_eq!(large["edit"]["fit"], json!("crop"));
    assert_eq!(qoi_header(&cached_master(env.cache(), small)), (8, 8, 3));
    assert_eq!(qoi_header(&cached_master(env.cache(), large)), (4, 4, 3));

    Ok(())
}

/// Every input that cannot be an image reads as `nil` and caches nothing.
#[test]
fn read_image_returns_nil_for_anything_that_is_not_an_image() -> Result<()> {
    let env = image_run("")?;
    let dir = env.library().join("A");
    env.write("library/A/notes.txt", "not an image")?;

    let cases = [
        "nil".to_string(),
        "''".to_string(),
        format!("'{}'", dir.display()),
        format!("'{}'", dir.join("missing.png").display()),
        format!("'{}'", dir.join("notes.txt").display()),
    ];

    for case in cases {
        let value = lua_json(&env, &format!("return d.fs.read_image({case})"))?;
        assert!(value.is_null(), "{case}: expected nil, got {value}");
    }

    assert_eq!(object_count(env.cache()), 0, "nothing is cached");

    Ok(())
}

/// The reader is memoized per entity: a replaced file keeps its first header
/// until the memo is cleared.
#[test]
fn read_image_is_memoized_within_one_entity() -> Result<()> {
    let env = image_run("")?;
    let engine = media::engine(&env)?;
    let cover = env.library().join("A/cover.png");
    let code = format!("return d.fs.read_image('{}').width", cover.display());

    let first: u32 = engine.runtime.lua.load(&code).eval().expect("first read");
    assert_eq!(first, 8);

    env.copy_image("wide_10x3.png", "library/A/cover.png")?;
    let cached: u32 = engine.runtime.lua.load(&code).eval().expect("cached read");
    assert_eq!(cached, 8, "the memo keeps the first header");

    engine.runtime.clear_entity_memo();
    let fresh: u32 = engine.runtime.lua.load(&code).eval().expect("fresh read");
    assert_eq!(fresh, 10, "a cleared memo re-probes the file");

    Ok(())
}

/// A lock is never an input, so reading one through `d.fs.read_image` fails the
/// compile like every other `d.fs` reader.
#[test]
fn read_image_refuses_a_lock_file_while_compiling() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function(ctx)
            return { sources = d.fs.read_image(ctx.path .. "/album.lock.json") }
        end)"#,
    )?;

    let err = album_lock(&env).expect_err("a lock read must fail");
    assert!(
        format!("{err:#}").contains("a lock is never an input"),
        "unexpected: {err:#}"
    );

    Ok(())
}

/// Replacing an image outside the entity dir marks the entity dirty, because
/// the read entered the external index like any other dependency.
#[test]
fn external_image_change_recompiles_its_entity() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &["01.flac"])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.copy_image("rgb_8x8.png", "external/size.png")?;
    let probe = env.external().join("size.png");
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }} }})
        local album = d.media.root("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        album.image("main", function()
            local info = d.fs.read_image("{probe}")
            return {{
                edit = {{ fit = {{ "crop", info.width, info.width }} }},
                sources = "cover.png",
            }}
        end)
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
        probe = probe.display(),
    ))?;

    let engine = media::media_engine(&env)?;
    datamile_media::update::run_local(
        &engine.shared(),
        None,
        None,
        ForceMode::Force,
        None,
        &LogSink,
    )?;

    env.copy_image("wide_10x3.png", "external/size.png")?;

    let states = datamile_cache::load_state(&env.state_file("album")?)?;
    let entry = states.values().next().expect("state entry");
    assert!(
        entry.files.keys().any(|path| path.ends_with("size.png")),
        "the external probe is a recorded input: {:?}",
        entry.files
    );

    let result = datamile_media::update::run_local(
        &engine.shared(),
        None,
        None,
        ForceMode::Preserve,
        None,
        &LogSink,
    )?;
    assert_eq!(result.updated, 1, "{result:?}");

    Ok(())
}

/// A source that does not decode is skipped, so one bad file does not block
/// the entity.
#[test]
fn undecodable_image_source_is_skipped() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function() return { sources = "cover.png" } end)"#,
    )?;
    env.write("library/A/cover.png", "not an image")?;

    let lock = album_lock(&env)?;
    assert!(
        lock["album"]["images"]["main"].is_null(),
        "no entry emitted"
    );

    Ok(())
}

/// A failed master write names the image and the source path.
#[test]
fn failed_master_write_names_the_image_and_source() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function() return { sources = "cover.png" } end)"#,
    )?;
    // `images` as a file makes every master write fail while the probe cache
    // still works under `objects/`.
    env.write("cache/images", "occupied")?;

    let err = album_lock(&env).expect_err("an unwritable master must fail");
    let message = format!("{err:#}");
    assert!(message.contains("image 'main'"), "unexpected: {message}");
    assert!(
        message.contains("cover.png"),
        "the source path is named: {message}"
    );

    Ok(())
}

/// Every malformed image spec fails the compile naming the image, so a typo
/// never becomes an identity copy.
#[test]
fn invalid_image_specs_fail_the_compile() -> Result<()> {
    let cases = [
        (
            r#"{ edit = {}, sources = "cover.png" }"#,
            "must not be empty",
        ),
        (
            r#"{ edit = { filter = "lanczos" }, sources = "cover.png" }"#,
            "'fit' must be a [mode, w, h] tuple",
        ),
        (
            r#"{ edit = "crop", sources = "cover.png" }"#,
            "'edit' must be a table",
        ),
        (
            r#"{ edit = { fit = { "crop", 4, 4 }, nope = 1 }, sources = "cover.png" }"#,
            "unknown key 'nope' in 'edit'",
        ),
        (
            r#"{ sources = "cover.png", nope = 1 }"#,
            "unknown key 'nope'",
        ),
        (
            r#"{ fit = { "crop", 4, 4 }, filter = "lanczos", sources = "cover.png" }"#,
            "must be moved inside 'edit'",
        ),
        (
            r"{ sources = 42 }",
            "'sources' must be a string or list of strings",
        ),
        (
            r#"{ sources = { "cover.png", 42 } }"#,
            "'sources' must be a string or list of strings",
        ),
    ];

    for (body, expected) in cases {
        let env = image_run(&format!(
            r#"album.image("main", function() return {body} end)"#
        ))?;
        let err = album_lock(&env).expect_err("invalid spec must fail");
        let message = format!("{err:#}");
        assert!(
            message.contains("image 'main'") && message.contains(expected),
            "{body}: unexpected error: {message}"
        );
    }

    Ok(())
}

/// A non-table image spec is rejected instead of being read as a namespace.
#[test]
fn non_table_image_spec_fails_the_compile() -> Result<()> {
    let env = image_run(r#"album.image("main", function() return "cover.png" end)"#)?;
    let err = album_lock(&env).expect_err("non-table spec must fail");
    let message = format!("{err:#}");
    assert!(
        message.contains("image 'main'") && message.contains("expected table"),
        "unexpected error: {message}"
    );

    Ok(())
}

/// `{ sources = nil }` is an empty Lua table, so it emits no entry; a broken
/// `edit` beside it still fails.
#[test]
fn empty_image_emits_no_entry_but_still_validates_edit() -> Result<()> {
    let env =
        image_run(r#"album.image("main", function() return { sources = nil } end)"#)?;
    let lock = album_lock(&env)?;
    assert!(
        lock["album"]["images"]["main"].is_null(),
        "no entry emitted"
    );

    let env = image_run(
        r#"album.image("main", function()
            return { edit = { fit = { "crop", 0, 0 } }, sources = nil }
        end)"#,
    )?;
    let err = album_lock(&env).expect_err("bad edit fails even without sources");
    assert!(
        format!("{err:#}").contains("image 'main'"),
        "unexpected: {err:#}"
    );

    Ok(())
}

/// A `fit` with a zero size fails the compile and names the image.
#[test]
fn invalid_image_fit_fails_the_compile() -> Result<()> {
    let env = image_run(
        r#"album.image("main", function()
            return { edit = { fit = { "crop", 0, 0 }, filter = "lanczos" } }
        end)"#,
    )?;
    let err = album_lock(&env).expect_err("bad fit must fail");
    assert!(
        format!("{err:#}").contains("image 'main'"),
        "unexpected: {err:#}"
    );

    Ok(())
}
