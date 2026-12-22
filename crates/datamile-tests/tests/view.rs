//! `POST /api/view` against a real daemon: ordered rows, branch trees, group
//! positions, chained groupers, and rejected requests.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

const CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache", state = "../state" },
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

local album = d.media("album", {
    init = "../library",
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

local book = d.media("book", {
    init = "../library",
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

-- Returns the observed groups in the declared order.
local function ordered(groups, order)
    local result = {}
    for _, wanted in ipairs(order) do
        for _, group in ipairs(groups) do
            if group == wanted then
                table.insert(result, group)
            end
        end
    end
    return result
end

d.grouper("genre", {
    reads = { "album.tags.genre", "book.tags.genre" },
    groups = function(groups)
        return ordered(groups, { "Rock", "Jazz" })
    end,
    select = function(genre)
        return genre
    end,
})
d.grouper("year", {
    reads = "album.tags.year",
    groups = function(groups)
        return ordered(groups, { "2002", "2001" })
    end,
    select = function(year)
        return year and string.format("%d", year)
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

/// The View returns rows from a set and a sequence, and rejects every bad name
/// and shape with a `400` that names the field.
/// This catches an endpoint that disagrees with the set or sequence contract.
#[tokio::test]
async fn view_rows_and_errors() -> Result<()> {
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
    assert!(body["targets"][0].get("tree").is_none());
    assert!(body.get("groups").is_none());

    let (_, filtered) =
        post_view(&server, json!({ "set": { "filter": "rock" } })).await?;
    assert_eq!(
        rows(&filtered),
        vec![("album".to_string(), "Artist - Zeta".to_string())]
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

    let (_, forward) =
        post_view(&server, json!({ "sequence": { "reverse": false } })).await?;
    assert_eq!(rows(&forward), rows(&body));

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

    let (_, empty) = post_view(&server, json!({ "set": { "or": [] } })).await?;
    assert_eq!(rows(&empty), Vec::<(String, String)>::new());

    let (_, not_album) =
        post_view(&server, json!({ "set": { "not": { "media": "album" } } })).await?;
    assert_eq!(
        rows(&not_album),
        vec![("book".to_string(), "Beta".to_string())]
    );

    let (_, absent_id) = post_view(
        &server,
        json!({ "set": { "media": "album", "id": "missing" } }),
    )
    .await?;
    assert_eq!(absent_id["targets"], json!([]));

    for (request, expected) in [
        (json!({ "sequence": {} }), "must carry 'order' or 'reverse'"),
        (json!({ "unknown": true }), "unknown field `unknown`"),
        (
            json!({ "set": { "filter": "missing" } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "set": { "grouper": "genre", "group": "Missing" } }),
            "unknown grouper group 'Missing'",
        ),
        (
            json!({ "set": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "set": { "media": "film" } }),
            "unknown media type 'film'",
        ),
        (
            json!({ "set": { "and": [{ "order": 3 }] } }),
            "and[0].order",
        ),
        (
            json!({ "sequence": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "groupers": ["missing"] }),
            "groupers[0]: unknown grouper 'missing'",
        ),
    ] {
        let (status, body) = post_view(&server, request).await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let error = body["error"].as_str().expect("error text");
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }

    server.shutdown().await
}

/// `branches` projects each row's tree, handles both forms, and rejects a bad
/// path or Media type key.
/// This catches a projection that invents keys or drops array positions.
#[tokio::test]
async fn view_branches_and_trees() -> Result<()> {
    let mut server = start_view_server().await?;

    let (_, envelope) = post_view(&server, json!({ "branches": [] })).await?;
    assert_eq!(
        envelope["targets"][0]["tree"]["album"]["id"],
        json!("Artist - Alpha")
    );

    let (_, whole) = post_view(&server, json!({ "branches": [[]] })).await?;
    assert_eq!(whole["targets"][0]["tree"]["id"], json!("Artist - Alpha"));
    assert_eq!(whole["targets"][0]["tree"]["tags"]["album"], json!("Alpha"));

    let (_, projected) = post_view(
        &server,
        json!({
            "branches": [
                ["tags", "album"],
                ["tags", "albumartist"],
                ["tags", "missing"],
                ["nodes", "track", 2, "tags", "title"]
            ]
        }),
    )
    .await?;
    let tree = &projected["targets"][0]["tree"];
    assert_eq!(tree["tags"]["album"], json!("Alpha"));
    assert_eq!(tree["tags"]["albumartist"], json!("Artist"));
    assert!(tree["tags"].get("missing").is_none());
    let tracks = tree["nodes"]["track"].as_array().expect("track array");
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0], Value::Null);
    assert!(tracks[1]["tags"]["title"].is_string());

    let (_, prefix) = post_view(
        &server,
        json!({ "branches": [["tags"], ["tags", "album"]] }),
    )
    .await?;
    assert_eq!(prefix["targets"][0]["tree"]["tags"]["genre"], json!("Jazz"));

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
        per_media["targets"][0]["tree"],
        json!({ "tags": { "album": "Alpha" } })
    );
    assert_eq!(
        per_media["targets"][2]["tree"],
        json!({ "tags": { "title": "Beta" } })
    );

    for (request, expected) in [
        (json!({ "branches": [[""]] }), "an empty key step"),
        (json!({ "branches": [[0]] }), "index 0; indexes start at 1"),
        (
            json!({ "branches": [[1]] }),
            "a branch must start with a key",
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

/// `groupers` returns positions in the returned rows in the Grouper order, and
/// a chain nests every level with top-level positions.
/// This catches groups computed from the wrong order or shifted chain indices.
#[tokio::test]
async fn view_groupers_and_chain() -> Result<()> {
    let mut server = start_view_server().await?;

    let (_, grouped) = post_view(&server, json!({ "groupers": ["genre"] })).await?;
    assert_eq!(
        grouped["groups"],
        json!([
            { "group": "Rock", "indices": [1] },
            { "group": "Jazz", "indices": [0, 2] }
        ])
    );

    let (_, chained) =
        post_view(&server, json!({ "groupers": ["genre", "year"] })).await?;
    assert_eq!(
        chained["groups"],
        json!([
            {
                "group": "Rock",
                "indices": [1],
                "groups": [ { "group": "2001", "indices": [1] } ]
            },
            {
                "group": "Jazz",
                "indices": [0, 2],
                "groups": [ { "group": "2002", "indices": [0] } ]
            }
        ])
    );

    server.shutdown().await
}
