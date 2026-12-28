//! `d.fs.read_audio` against a real tagged MPEG file, driven through
//! `preview_root`.

use std::fs;

use anyhow::Result;
use datamile_tests::{TestEnv, media};
use serde_json::{Value, json};

/// Small tagged MPEG file, copied here so no test reads another crate's tree.
const FIXTURE_MP3: &[u8] = include_bytes!("../fixtures/audio/full_test.mp3");

/// An album root holding the fixture, with the probe tags below.
fn audio_run() -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    fs::write(env.path("library/A/sample.mp3"), FIXTURE_MP3)?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        local function audio(ctx)
            return d.fs.read_audio(ctx.path .. "/sample.mp3")
        end
        album.tag("artist", function(ctx) return audio(ctx).tags.artist end)
        album.info("sample_rate", function(ctx) return audio(ctx).physics.sample_rate end)
        album.info("channels", function(ctx) return audio(ctx).physics.channels end)
        album.tag("format", function(ctx) return audio(ctx).physics.format end)
        album.info("duration_ms", function(ctx) return audio(ctx).physics.duration_ms end)
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    Ok(env)
}

/// The reader returns the artist tag and the MPEG stream physics.
#[test]
fn read_audio_reports_tags_and_physics() -> Result<()> {
    let env = audio_run()?;
    let lock: Value = media::preview_lock(&env, "album", &env.library().join("A"))?;
    let tags = &lock["album"]["tags"];
    let info = &lock["album"]["info"];

    assert_eq!(tags["artist"], json!("Foo artist"));
    assert_eq!(tags["format"], json!("Mpeg"));
    assert_eq!(info["sample_rate"], json!(48_000));
    assert_eq!(info["channels"], json!(2));
    assert!(
        info["duration_ms"].as_u64().unwrap_or(0) > 0,
        "duration must be positive: {info:?}"
    );

    Ok(())
}

/// Several reads of the same file in one compile reuse one cache blob.
#[test]
fn read_audio_caches_one_object_per_file() -> Result<()> {
    let env = audio_run()?;
    media::preview_lock(&env, "album", &env.library().join("A"))?;

    assert_eq!(
        media::object_count(env.cache())?,
        1,
        "expected a single object blob"
    );

    Ok(())
}
