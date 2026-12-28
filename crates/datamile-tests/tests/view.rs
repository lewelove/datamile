//! `POST /api/view` against a real daemon: ordered targets, branch trees,
//! split buckets, and rejected requests.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

const CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

local track = d.node("track", {
    select = function(ctx)
        return d.fs.files(ctx.path, { ext = "flac", paths_only = true })
    end,
    sort = function(ctx)
        return { ctx.tags.tracknumber }
    end,
})
track.tag("title", function(ctx)
    return ctx.location.path
end)
track.tag("tracknumber", function(ctx)
    return d.str.leading_int(ctx.location.path)
end)

local album = d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir)
        return d.fs.roots(dir, "album.toml")
    end,
    id = function(ctx)
        return ctx.tags.albumartist .. " - " .. ctx.tags.album
    end,
    nodes = { "track" },
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).albumartist
end)
album.tag("genre", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).genre
end)
album.tag("year", function(ctx)
    return tonumber(d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).year)
end)
album.info("year", function(ctx)
    return tonumber(d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).year)
end)

local book = d.media("book", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir)
        return d.fs.roots(dir, "book.toml")
    end,
    id = function(ctx)
        return ctx.tags.title
    end,
})
book.tag("title", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "book.toml")).title
end)
book.tag("genre", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "book.toml")).genre
end)

d.filter("rock", {
    reads = "album.tags.genre",
    match = function(genre)
        return genre == "Rock"
    end,
})

-- Returns the observed values in the declared order.
local function ordered(values, order)
    local result = {}
    for _, wanted in ipairs(order) do
        for _, value in ipairs(values) do
            if value == wanted then
                table.insert(result, value)
            end
        end
    end
    return result
end

d.facet("genre", {
    reads = { "album.tags.genre", "book.tags.genre" },
    select = function(genre)
        return genre
    end,
    values = function(values)
        return ordered(values, { "Rock", "Jazz" })
    end,
})
d.facet("year", {
    reads = "album.tags.year",
    select = function(year)
        return year and string.format("%d", year)
    end,
    values = function(values)
        return ordered(values, { "2002", "2001" })
    end,
})

d.order("alpha", {
    reads = { "album.tags.album", "book.tags.title" },
    sort = function(value)
        return value
    end,
})
d.order("default", {
    reads = { "album.tags.album", "book.tags.title" },
    sort = function(value)
        return value
    end,
})
"#;

fn add_album(
    env: &TestEnv,
    dir: &str,
    album: &str,
    genre: &str,
    year: u32,
) -> Result<()> {
    env.write(
        &format!("library/{dir}/album.toml"),
        &format!(
            "album = \"{album}\"\nalbumartist = \"Artist\"\ngenre = \"{genre}\"\nyear = {year}\n"
        ),
    )?;
    env.write(&format!("library/{dir}/01.flac"), "audio")?;
    env.write(&format!("library/{dir}/02.flac"), "audio")?;
    Ok(())
}

fn add_book(env: &TestEnv, dir: &str, title: &str, genre: &str) -> Result<()> {
    env.write(
        &format!("library/{dir}/book.toml"),
        &format!("title = \"{title}\"\ngenre = \"{genre}\"\n"),
    )
}

/// One daemon with two albums and one book, compiled and ready to query.
async fn start_view_server() -> Result<TestServer> {
    let env = TestEnv::blank()?;
    env.write_config(CONFIG)?;
    add_album(&env, "A", "Zeta", "Rock", 2001)?;
    add_album(&env, "B", "Alpha", "Jazz", 2002)?;
    add_book(&env, "C", "Beta", "Jazz")?;
    TestServer::start(&env).await
}

async fn post_view(server: &TestServer, body: Value) -> Result<(StatusCode, Value)> {
    let response = server.post_json("/api/view", &body).await?;
    let status = response.status();
    let body: Value = response.json().await?;
    Ok((status, body))
}

fn rows(body: &Value) -> Vec<(String, String)> {
    body["targets"]
        .as_array()
        .expect("targets array")
        .iter()
        .map(|row| {
            (
                row["media"].as_str().expect("media").to_string(),
                row["id"].as_str().expect("id").to_string(),
            )
        })
        .collect()
}

fn target_tree<'a>(body: &'a Value, media: &str, id: &str) -> Option<&'a Value> {
    body.get("trees")?.get(media)?.get(id)
}

fn target(media: &str, id: &str) -> Value {
    json!({ "media": media, "id": id })
}

/// The View returns targets from a predicate and sequence, and rejects every
/// bad name and shape with a `400` that names the field.
/// This catches a View that ignores a predicate, sequence, or facet value.
#[tokio::test]
async fn view_targets_and_errors() -> Result<()> {
    let mut server = start_view_server().await?;

    let (status, body) = post_view(&server, json!({})).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        rows(&body),
        vec![
            ("album".to_string(), "Artist - Alpha".to_string()),
            ("album".to_string(), "Artist - Zeta".to_string()),
            ("book".to_string(), "Beta".to_string()),
        ]
    );
    assert!(body.get("trees").is_none());
    assert!(body.get("buckets").is_none());

    let (_, filtered) =
        post_view(&server, json!({ "predicate": { "filter": "rock" } })).await?;
    assert_eq!(
        rows(&filtered),
        vec![("album".to_string(), "Artist - Zeta".to_string())]
    );

    let (_, facet_value) = post_view(
        &server,
        json!({ "predicate": { "facet": "genre", "value": "Jazz" } }),
    )
    .await?;
    assert_eq!(
        rows(&facet_value),
        vec![
            ("album".to_string(), "Artist - Alpha".to_string()),
            ("book".to_string(), "Beta".to_string()),
        ]
    );

    let (_, ordered) =
        post_view(&server, json!({ "sequence": { "order": "alpha" } })).await?;
    assert_eq!(
        rows(&ordered),
        vec![
            ("album".to_string(), "Artist - Alpha".to_string()),
            ("book".to_string(), "Beta".to_string()),
            ("album".to_string(), "Artist - Zeta".to_string()),
        ]
    );

    let (_, user_default) =
        post_view(&server, json!({ "sequence": { "order": "default" } })).await?;
    assert_eq!(rows(&user_default), rows(&ordered));

    let (_, reversed) =
        post_view(&server, json!({ "sequence": { "reverse": true } })).await?;
    assert_eq!(
        rows(&reversed),
        vec![
            ("book".to_string(), "Beta".to_string()),
            ("album".to_string(), "Artist - Zeta".to_string()),
            ("album".to_string(), "Artist - Alpha".to_string()),
        ]
    );

    let (_, empty) = post_view(&server, json!({ "predicate": { "or": [] } })).await?;
    assert_eq!(rows(&empty), Vec::<(String, String)>::new());

    let (_, not_album) = post_view(
        &server,
        json!({ "predicate": { "not": { "media": "album" } } }),
    )
    .await?;
    assert_eq!(
        rows(&not_album),
        vec![("book".to_string(), "Beta".to_string())]
    );

    let (_, absent_id) = post_view(
        &server,
        json!({ "predicate": { "media": "album", "id": "missing" } }),
    )
    .await?;
    assert_eq!(absent_id["targets"], json!([]));

    server.shutdown().await
}

/// Bad View names and shapes fail with a `400` that names the field path.
/// This catches a parser that accepts an old field or returns no field path.
#[tokio::test]
async fn view_request_errors_name_the_field() -> Result<()> {
    let mut server = start_view_server().await?;

    for (request, expected) in [
        (json!({ "sequence": {} }), "must carry 'order' or 'reverse'"),
        (json!({ "unknown": true }), "unknown field `unknown`"),
        (json!({ "set": true }), "unknown field `set`"),
        (
            json!({ "predicate": { "filter": "missing" } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "predicate": { "facet": "genre", "value": "Missing" } }),
            "unknown facet value 'Missing' for facet 'genre'",
        ),
        (
            json!({ "predicate": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "predicate": { "media": "film" } }),
            "unknown media type 'film'",
        ),
        (
            json!({ "predicate": { "and": [{ "order": 3 }] } }),
            "and[0].order",
        ),
        (
            json!({ "sequence": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "split": ["genre"] }),
            "split[0]: expected an object, got string",
        ),
        (
            json!({ "split": [{ "facet": "missing" }] }),
            "split[0]: unknown facet 'missing'",
        ),
        (json!([]), "expected an object"),
        (
            json!({ "unknown": true, "predicate": 5 }),
            "unknown field `unknown`",
        ),
        (
            json!({ "predicate": { "filter": "missing" }, "sequence": {} }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "sequence": { "order": "missing" }, "split": 5 }),
            "unknown order 'missing'",
        ),
        (
            json!({ "split": [{ "facet": "missing" }], "branches": 5 }),
            "unknown facet 'missing'",
        ),
        (
            json!({ "branches": { "film": 5 } }),
            "branches: unknown media type 'film'",
        ),
        (
            json!({ "branches": { "book": 5, "album": 5 } }),
            "branches.album: expected a list of steps lists",
        ),
    ] {
        let (status, body) = post_view(&server, request).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let error = body["error"].as_str().expect("error text");
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }

    server.shutdown().await
}

/// `branches` projects each target's tree under `trees`, handles the Media map,
/// and rejects a bad path or Media type key.
/// This catches a tree that invents keys or drops array positions.
#[tokio::test]
async fn view_branches_and_trees() -> Result<()> {
    let mut server = start_view_server().await?;

    let (_, empty_map) = post_view(&server, json!({ "branches": {} })).await?;
    assert_eq!(empty_map["trees"], json!({}));
    assert_eq!(empty_map["targets"].as_array().expect("targets").len(), 3);

    let (_, envelope) =
        post_view(&server, json!({ "branches": { "album": [] } })).await?;
    assert_eq!(
        target_tree(&envelope, "album", "Artist - Alpha").expect("tree")["album"]["id"],
        json!("Artist - Alpha")
    );

    let (_, whole) = post_view(&server, json!({ "branches": { "album": [[]] } })).await?;
    let tree = target_tree(&whole, "album", "Artist - Alpha").expect("tree");
    assert_eq!(tree["id"], json!("Artist - Alpha"));
    assert_eq!(tree["tags"]["album"], json!("Alpha"));

    let (_, projected) = post_view(
        &server,
        json!({
            "branches": {
                "album": [
                    ["tags", "album"],
                    ["tags", "albumartist"],
                    ["tags", "missing"],
                    ["info", "year"],
                    ["nodes", "track", 2, "tags", "title"]
                ]
            }
        }),
    )
    .await?;
    let tree = target_tree(&projected, "album", "Artist - Alpha").expect("tree");
    assert_eq!(tree["tags"]["album"], json!("Alpha"));
    assert_eq!(tree["tags"]["albumartist"], json!("Artist"));
    assert_eq!(tree["info"]["year"], json!(2002));
    assert!(tree["tags"].get("missing").is_none());
    let tracks = tree["nodes"]["track"].as_array().expect("track array");
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0], Value::Null);
    assert!(tracks[1]["tags"]["title"].is_string());

    let (_, prefix) = post_view(
        &server,
        json!({ "branches": { "album": [["tags"], ["tags", "album"]] } }),
    )
    .await?;
    assert_eq!(
        target_tree(&prefix, "album", "Artist - Alpha").expect("tree")["tags"]["genre"],
        json!("Jazz")
    );

    let (_, per_media) = post_view(
        &server,
        json!({
            "branches": {
                "album": [["tags", "album"]],
                "book": [["tags", "title"]]
            }
        }),
    )
    .await?;
    assert_eq!(
        target_tree(&per_media, "album", "Artist - Alpha"),
        Some(&json!({ "tags": { "album": "Alpha" } }))
    );
    assert_eq!(
        target_tree(&per_media, "book", "Beta"),
        Some(&json!({ "tags": { "title": "Beta" } }))
    );

    for (request, expected) in [
        (
            json!({ "branches": { "album": [[""]] } }),
            "an empty key step",
        ),
        (
            json!({ "branches": { "album": [[0]] } }),
            "index 0; indexes start at 1",
        ),
        (
            json!({ "branches": { "album": [[1]] } }),
            "a branch must start with a key",
        ),
        (
            json!({ "branches": [["tags"]] }),
            "branches: expected an object",
        ),
        (
            json!({ "branches": { "album": "tags" } }),
            "branches.album: expected a list of steps lists",
        ),
        (
            json!({ "branches": { "film": [] } }),
            "branches: unknown media type 'film'",
        ),
    ] {
        let (status, body) = post_view(&server, request).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let error = body["error"].as_str().expect("error text");
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }

    server.shutdown().await
}

/// Single Entity and full Lock reads use View predicates and branches.
/// This catches an Entity read that misses the tree or returns a stale tree.
#[tokio::test]
async fn entity_reads_use_view_branches() -> Result<()> {
    let mut server = start_view_server().await?;

    let (status, whole) = post_view(
        &server,
        json!({
            "predicate": { "media": "album", "id": "Artist - Alpha" },
            "branches": { "album": [[]] }
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(whole["targets"], json!([target("album", "Artist - Alpha")]));
    let tree = target_tree(&whole, "album", "Artist - Alpha").expect("tree");
    assert_eq!(tree["id"], json!("Artist - Alpha"));
    assert_eq!(tree["tags"]["album"], json!("Alpha"));

    let (_, envelope) = post_view(
        &server,
        json!({
            "predicate": { "media": "album", "id": "Artist - Alpha" },
            "branches": { "album": [] }
        }),
    )
    .await?;
    let tree = target_tree(&envelope, "album", "Artist - Alpha").expect("tree");
    assert_eq!(tree["album"]["id"], json!("Artist - Alpha"));

    let (_, missing) = post_view(
        &server,
        json!({
            "predicate": { "media": "album", "id": "missing" },
            "branches": { "album": [[]] }
        }),
    )
    .await?;
    assert_eq!(missing["targets"], json!([]));
    assert_eq!(missing["trees"], json!({}));

    server.shutdown().await
}

/// `split` nests buckets in facet value order, and bucket membership uses
/// canonical target identity order.
/// This catches buckets in View order or a nested split with wrong order.
#[tokio::test]
async fn view_split_buckets_and_chain() -> Result<()> {
    let mut server = start_view_server().await?;

    let (_, split) =
        post_view(&server, json!({ "split": [{ "facet": "genre" }] })).await?;
    assert_eq!(
        split["buckets"],
        json!([
            {
                "facet": "genre",
                "value": "Rock",
                "targets": [target("album", "Artist - Zeta")]
            },
            {
                "facet": "genre",
                "value": "Jazz",
                "targets": [
                    target("album", "Artist - Alpha"),
                    target("book", "Beta")
                ]
            }
        ])
    );

    let (_, chained) = post_view(
        &server,
        json!({ "split": [{ "facet": "genre" }, { "facet": "year" }] }),
    )
    .await?;
    assert_eq!(
        chained["buckets"],
        json!([
            {
                "facet": "genre",
                "value": "Rock",
                "targets": [target("album", "Artist - Zeta")],
                "buckets": [
                    {
                        "facet": "year",
                        "value": "2001",
                        "targets": [target("album", "Artist - Zeta")]
                    }
                ]
            },
            {
                "facet": "genre",
                "value": "Jazz",
                "targets": [
                    target("album", "Artist - Alpha"),
                    target("book", "Beta")
                ],
                "buckets": [
                    {
                        "facet": "year",
                        "value": "2002",
                        "targets": [target("album", "Artist - Alpha")]
                    }
                ]
            }
        ])
    );

    server.shutdown().await
}
