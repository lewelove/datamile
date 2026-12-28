//! Full `init.lua` compilation and node ordering through the public
//! `preview_root` entrypoint.
//!
//! These tests inspect the lock JSON only. Writing the lock is the update
//! pass's job, and `update_local.rs` covers it.

use anyhow::Result;
use datamile_tests::{TestEnv, media};
use serde_json::{Value, json};

/// The standard album schema from the `album_basic` fixture.
fn fixture() -> Result<TestEnv> {
    TestEnv::new("album_basic")
}

/// An album root with no extra hooks, plus `decls`.
fn album_run(decls: &str) -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&media::album_schema(&env, decls))?;
    Ok(env)
}

/// One root with a single `item` node list. `decl` is the full node
/// declaration under test, so each test writes only the hooks it needs.
fn node_sort_run(decl: &str) -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        {decl}
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            ctx = function(ctx) ctx.prefix = "track:" end,
            id = function() return "a" end,
            nodes = {{ "item" }},
        }})
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    Ok(env)
}

/// The compiled lock of the single album.
fn compile_lock(env: &TestEnv) -> Result<Value> {
    media::preview_lock(env, "album", &env.library().join("A"))
}

/// `title` tags of the compiled `item` nodes, in lock order.
fn item_titles(lock: &Value) -> Vec<Value> {
    lock["album"]["nodes"]["item"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["tags"].get("title").cloned().unwrap_or(Value::Null))
        .collect()
}

/// One root emits physical tracks, a virtual node and an image, each with its
/// own location and key order.
#[test]
fn compile_emits_physical_and_virtual_nodes_and_images() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["02.flac", "01.flac"])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;

    let root = env.library().join("A");
    let lock = media::preview_lock(&env, "album", &root)?;
    let album = &lock["album"];

    assert_eq!(album["id"], json!("Artist - A"));
    assert_eq!(album["location"]["kind"], json!("dir"));
    assert_eq!(
        album["location"]["path"],
        json!(root.canonicalize()?.to_string_lossy())
    );
    assert!(
        album["location"].get("mtime").is_none(),
        "dirs carry no mtime"
    );

    let tracks = album["nodes"]["track"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0]["location"]["kind"], json!("file"));
    assert_eq!(
        tracks[0]["location"]["path"],
        json!(root.canonicalize()?.join("01.flac").to_string_lossy())
    );
    assert!(tracks[0]["location"]["byte_size"].as_u64().unwrap_or(0) > 0);
    assert!(tracks[0]["location"]["mtime"].as_u64().unwrap_or(0) > 0);

    let bonus = &album["nodes"]["bonus"][0];
    assert!(
        bonus.get("location").is_none(),
        "virtual node has no location"
    );
    assert_eq!(bonus["tags"]["title"], json!("Virtual"));

    let image = &album["images"]["main"][0];
    assert!(image["source"]["file"].get("hash").is_none());
    assert_eq!(
        image["source"]["file"]["path"],
        json!(root.canonicalize()?.join("cover.png").to_string_lossy())
    );
    assert!(image["address"].as_str().is_some_and(|a| a.len() == 16));

    Ok(())
}

/// Lock keys are pinned, not alphabetical: primitives lead in a fixed order and
/// every other key sorts after them. Location and image entries pin their own.
#[test]
fn lock_orders_root_and_node_primitives_first() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;

    let lock = compile_lock(&env)?;

    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };

    assert_eq!(
        keys(&lock["album"]),
        ["id", "location", "tags", "objects", "images", "nodes"]
    );
    assert_eq!(keys(&lock["album"]["location"]), ["kind", "path"]);
    assert_eq!(
        keys(&lock["album"]["nodes"]["track"][0]),
        ["location", "tags", "objects"]
    );
    assert_eq!(
        keys(&lock["album"]["nodes"]["track"][0]["location"]),
        ["kind", "path", "byte_size", "mtime"]
    );

    let image = &lock["album"]["images"]["main"][0];
    assert_eq!(
        keys(image),
        ["address", "width", "height", "edit", "source"]
    );
    assert_eq!(keys(&image["edit"]), ["fit", "filter"]);
    assert_eq!(
        keys(&image["source"]["file"]),
        ["path", "byte_size", "mtime"]
    );

    Ok(())
}

/// A tag is a scalar or a scalar list. A nested table must fail the compile
/// instead of leaking into the lock.
#[test]
fn compile_rejects_a_nested_tag() -> Result<()> {
    let env = album_run(r#"album.tag("bad", function() return { a = 1 } end)"#)?;
    let err = compile_lock(&env).expect_err("a nested tag must fail");

    assert!(
        format!("{err:#}").contains("tag 'bad'"),
        "unexpected: {err:#}"
    );

    Ok(())
}

/// A list mixing scalars is not a tag list: the compile fails loudly.
#[test]
fn compile_rejects_a_mixed_tag_list() -> Result<()> {
    let env = album_run(r#"album.tag("bad", function() return { 1, "two" } end)"#)?;
    let err = compile_lock(&env).expect_err("a mixed list must fail");
    let message = format!("{err:#}");

    assert!(
        message.contains("tag 'bad'") && message.contains("homogeneous"),
        "unexpected: {message}"
    );

    Ok(())
}

/// serde turns a non-finite float into `null`, so compile refuses it before the
/// tag silently disappears.
#[test]
fn compile_rejects_a_non_finite_tag() -> Result<()> {
    let env = album_run(r#"album.tag("bad", function() return 0 / 0 end)"#)?;
    let err = compile_lock(&env).expect_err("a non-finite tag must fail");
    let message = format!("{err:#}");

    assert!(
        message.contains("tag 'bad'") && message.contains("finite"),
        "unexpected: {message}"
    );

    Ok(())
}

/// `ctx` body hooks run before tags/id and expose parent state to children.
#[test]
fn ctx_hooks_populate_the_compilation_context() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.write("library/A/01.flac", "audio")?;
    env.write_config(&format!(
        r#"
        d.config({{ mpd = {{ enabled = false }} }})
        local track = d.node("track", {{
            ctx = function(ctx)
                ctx.marker = ctx.parent.marker .. "-track"
            end,
            select = function(ctx)
                return d.fs.files(ctx.path, {{ ext = "flac", paths_only = true }})
            end,
        }})
        track.tag("title", function(ctx) return ctx.marker end)

        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            ctx = function(ctx) ctx.marker = "album" end,
            id = function(ctx) return ctx.marker end,
            nodes = {{ "track" }},
        }})
        album.tag("album", function(ctx) return ctx.marker end)
        "#,
        lib = env.library().display()
    ))?;

    let lock = compile_lock(&env)?;

    assert_eq!(lock["album"]["id"], json!("album"));
    assert_eq!(lock["album"]["tags"]["album"], json!("album"));
    assert_eq!(
        lock["album"]["nodes"]["track"][0]["tags"]["title"],
        json!("album-track")
    );

    Ok(())
}

/// Two objects that read each other fail the compile instead of recursing
/// until the stack runs out.
#[test]
fn cyclic_objects_fail_the_compile() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.write_config(&format!(
        r#"
        d.config({{ mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        album.object("a", function(ctx) return ctx.objects.b end)
        album.object("b", function(ctx) return ctx.objects.a end)
        "#,
        lib = env.library().display()
    ))?;

    let err = compile_lock(&env).expect_err("cycle must fail");
    assert!(format!("{err:#}").contains("cyclic"), "unexpected: {err:#}");

    Ok(())
}

/// A lock is never an input: a hook that reads `album.lock.json` fails the
/// compile instead of feeding one lock into the next.
#[test]
fn compile_refuses_to_read_a_lock_file() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.write("library/A/album.lock.json", "{}")?;
    env.write_config(&format!(
        r#"
        d.config({{ mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        album.tag("leak", function(ctx)
            return d.fs.read_json(ctx.path .. "/album.lock.json")
        end)
        "#,
        lib = env.library().display()
    ))?;

    let err = media::preview_lock_json(&env, "album", &env.library().join("A"))
        .expect_err("a lock read must fail the compile");
    assert!(
        format!("{err:#}").contains("a lock is never an input"),
        "unexpected: {err:#}"
    );

    Ok(())
}

/// A tree of nodes keeps its nested shape: seasons hold episodes, and each
/// level carries its own location.
#[test]
fn multi_level_tree_nests_seasons_and_episodes() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write("library/Show/show.toml", "show = \"Show\"\n")?;
    env.write("library/Show/Season 1/E01.mkv", "video")?;
    env.write_config(&format!(
        r#"
        d.config({{ mpd = {{ enabled = false }} }})
        local episode = d.node("episode", {{
            select = function(ctx)
                return d.fs.files(ctx.path, {{ ext = "mkv", paths_only = true }})
            end,
        }})

        local season = d.node("season", {{
            select = function(ctx)
                return d.fs.dirs(ctx.path, {{ paths_only = true }})
            end,
            nodes = {{ "episode" }},
        }})
        season.tag("name", function(ctx) return ctx.location.path end)

        local show = d.media("show", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "show.toml") end,
            id = function(ctx) return ctx.path:match("[^/]+$") end,
            nodes = {{ "season" }},
        }})
        show.tag("show", function(ctx) return d.fs.basename(ctx.path) end)
        "#,
        lib = env.library().display()
    ))?;

    let lock = media::preview_lock(&env, "show", &env.library().join("Show"))?;
    let season = &lock["show"]["nodes"]["season"][0];
    assert_eq!(season["location"]["kind"], json!("dir"));
    assert!(
        season["location"].get("mtime").is_none(),
        "dirs carry no mtime"
    );
    assert_eq!(
        season["nodes"]["episode"][0]["location"]["path"],
        json!(
            env.library()
                .join("Show")
                .canonicalize()?
                .join("Season 1/E01.mkv")
                .to_string_lossy()
        )
    );

    Ok(())
}

/// A node target outside the entity dir stores its absolute path. A symlink
/// inside the dir stores its canonical target path.
#[test]
fn compile_stores_absolute_paths_for_outside_and_symlinked_nodes() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local item = d.node("item", {{
            select = function(ctx) return {{ ctx.path .. "/../shared.flac", ctx.path .. "/link.flac" }} end,
        }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
            nodes = {{ "item" }},
        }})
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    env.add_album("A", &[])?;
    env.write("library/shared.flac", "audio")?;
    env.write("library/other.flac", "audio")?;
    std::os::unix::fs::symlink(
        env.library().join("other.flac"),
        env.library().join("A/link.flac"),
    )?;

    let lock = media::preview_lock(&env, "album", &env.library().join("A"))?;
    let outside = env
        .library()
        .join("shared.flac")
        .canonicalize()?
        .to_string_lossy()
        .to_string();
    let linked = env
        .library()
        .join("other.flac")
        .canonicalize()?
        .to_string_lossy()
        .to_string();
    let paths: Vec<&str> = lock["album"]["nodes"]["item"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["location"]["path"].as_str().expect("path"))
        .collect();

    assert_eq!(paths, [outside.as_str(), linked.as_str()]);

    Ok(())
}

/// The `read_toml` memo belongs to one compile: the next compile on the same
/// host reads the edited manifest instead of the value the first one cached.
#[test]
fn read_toml_is_not_cached_across_compiles() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let root = env.library().join("A");
    let loaded = datamile_domain::load_config_only(&env.config_path())?;

    let lock = media::preview_lock_on(&loaded, &env, "album", &root)?;
    assert_eq!(lock["album"]["tags"]["album"], json!("A"));

    env.write(
        "library/A/album.toml",
        "album = \"Changed\"\nalbumartist = \"Artist\"\n",
    )?;

    let lock = media::preview_lock_on(&loaded, &env, "album", &root)?;
    assert_eq!(lock["album"]["tags"]["album"], json!("Changed"));

    Ok(())
}

/// A numeric scalar key orders nodes by value, and `sort` sees both the tags
/// and the lazy objects computed before it runs.
#[test]
fn node_sort_orders_numeric_scalars() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { n = 2 }, { n = 10 }, { n = 1 } }
            end,
            sort = function(ctx) return ctx.objects.info.rank end,
        })
        item.tag("title", function(ctx) return tostring(ctx.item.n) end)
        item.tag("n", function(ctx) return ctx.item.n end)
        item.object("info", function(ctx) return { rank = ctx.tags.n } end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["1", "2", "10"]);

    Ok(())
}

/// Strings use natural comparison, so `track 2` comes before `track 10`.
#[test]
fn node_sort_orders_strings_naturally() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { t = "track 10" }, { t = "track 2" }, { t = "track 1" } }
            end,
            sort = function(ctx) return ctx.item.t end,
        })
        item.tag("title", function(ctx) return ctx.item.t end)
        "#,
    )?;

    assert_eq!(
        item_titles(&compile_lock(&env)?),
        ["track 1", "track 2", "track 10"]
    );

    Ok(())
}

/// A missing key is `Null` and sorts after every present value.
#[test]
fn node_sort_places_null_last() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { t = "b" }, { t = {} }, {}, { t = "a" } }
            end,
            sort = function(ctx) return ctx.item.t end,
        })
        item.tag("title", function(ctx) return ctx.item.t end)
        item.object("info", function(_ctx) return { seen = true } end)
        "#,
    )?;

    assert_eq!(
        item_titles(&compile_lock(&env)?),
        vec![json!("a"), json!("b"), Value::Null, Value::Null]
    );

    Ok(())
}

/// A middle `nil` slot keeps its place in a three-field tuple: `{ 1, nil, 0 }`
/// sorts after `{ 1, 5, 9 }`, while a compacted key would sort before it.
#[test]
fn node_sort_preserves_middle_nil_tuple_slots() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { name = "A", a = 1, c = 0 }, { name = "B", a = 1, b = 5, c = 9 } }
            end,
            sort = function(ctx) return { ctx.item.a, ctx.item.b, ctx.item.c } end,
        })
        item.tag("title", function(ctx) return ctx.item.name end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["B", "A"]);

    Ok(())
}

/// A flat tuple sorts lexicographically, field by field.
#[test]
fn node_sort_orders_flat_tuples_lexicographically() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { disc = 2, track = 1 }, { disc = 1, track = 2 }, { disc = 1, track = 1 } }
            end,
            sort = function(ctx) return { ctx.item.disc, ctx.item.track } end,
        })
        item.tag("title", function(ctx)
            return ctx.item.disc .. "." .. ctx.item.track
        end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["1.1", "1.2", "2.1"]);

    Ok(())
}

/// A leading `nil` slot keeps its place, so `{ nil, 2 }` sorts after `{ 1, 9 }`
/// instead of shifting the track into the first slot.
#[test]
fn node_sort_preserves_leading_nil_tuple_slots() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { track = 2 }, { disc = 1, track = 9 } }
            end,
            sort = function(ctx) return { ctx.item.disc, ctx.item.track } end,
        })
        item.tag("title", function(ctx)
            return tostring(ctx.item.disc) .. ":" .. ctx.item.track
        end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["1:9", "nil:2"]);

    Ok(())
}

/// A physical node sees its location and its parent's context inside `sort`.
#[test]
fn node_sort_receives_location_and_parent() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(ctx)
                return d.fs.files(ctx.path, { ext = "flac", paths_only = true })
            end,
            sort = function(ctx) return ctx.parent.prefix .. ctx.location.path end,
        })
        "#,
    )?;
    env.write("library/A/10.flac", "audio")?;
    env.write("library/A/2.flac", "audio")?;

    let lock = compile_lock(&env)?;
    let paths: Vec<String> = lock["album"]["nodes"]["item"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["location"]["path"].as_str().expect("path").to_string())
        .collect();
    let root = env.library().join("A").canonicalize()?;
    let expected = [
        root.join("2.flac").to_string_lossy().to_string(),
        root.join("10.flac").to_string_lossy().to_string(),
    ];

    assert_eq!(paths, expected);

    Ok(())
}

/// Without `sort`, `select` order is the lock order.
#[test]
fn node_without_sort_keeps_select_order() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { t = "b" }, { t = "a" } } end,
        })
        item.tag("title", function(ctx) return ctx.item.t end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["b", "a"]);

    Ok(())
}

/// Physical nodes tying on the sort key break ties naturally by location path,
/// even when `select` returned them in reverse order.
#[test]
fn node_sort_ties_physical_nodes_by_natural_path() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(ctx) return { ctx.path .. "/10.flac", ctx.path .. "/2.flac" } end,
            sort = function(_ctx) return nil end,
        })
        item.tag("title", function(ctx) return d.fs.basename(ctx.location.path) end)
        "#,
    )?;
    env.write("library/A/10.flac", "audio")?;
    env.write("library/A/2.flac", "audio")?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["2.flac", "10.flac"]);

    Ok(())
}

/// Virtual nodes tying on the sort key keep the order `select` returned.
#[test]
fn node_sort_ties_keep_virtual_select_order() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { t = "c" }, { t = "a" }, { t = "b" } } end,
            sort = function(_ctx) return 0 end,
        })
        item.tag("title", function(ctx) return ctx.item.t end)
        "#,
    )?;

    assert_eq!(item_titles(&compile_lock(&env)?), ["c", "a", "b"]);

    Ok(())
}

/// A mixed list puts physical nodes first by path, then virtual nodes in
/// `select` order, whatever order `select` used.
#[test]
fn node_sort_breaks_mixed_node_ties_deterministically() -> Result<()> {
    for (order, expected) in [
        (
            r#"ctx.path .. "/10.flac", { t = "v1" }, ctx.path .. "/2.flac", { t = "v2" }"#,
            ["2.flac", "10.flac", "v1", "v2"],
        ),
        (
            r#"{ t = "v2" }, ctx.path .. "/2.flac", { t = "v1" }, ctx.path .. "/10.flac""#,
            ["2.flac", "10.flac", "v2", "v1"],
        ),
    ] {
        let env = node_sort_run(&format!(
            r#"
            local item = d.node("item", {{
                select = function(ctx) return {{ {order} }} end,
                sort = function(_ctx) return 0 end,
            }})
            item.tag("title", function(ctx)
                if ctx.location then return d.fs.basename(ctx.location.path) end
                return ctx.item.t
            end)
            "#
        ))?;
        env.write("library/A/10.flac", "audio")?;
        env.write("library/A/2.flac", "audio")?;

        assert_eq!(
            item_titles(&compile_lock(&env)?),
            expected,
            "order: {order}"
        );
    }

    Ok(())
}

/// Every nested node level applies its own `sort` independently.
#[test]
fn nested_node_sorts_apply_at_every_level() -> Result<()> {
    let env = node_sort_run(
        r#"
        local episode = d.node("episode", {
            select = function(ctx) return ctx.item.eps end,
            sort = function(ctx) return ctx.item.t end,
        })
        episode.tag("title", function(ctx) return tostring(ctx.item.t) end)

        local item = d.node("item", {
            select = function(_ctx)
                return {
                    { name = "S2", eps = { { t = 2 }, { t = 1 } } },
                    { name = "S1", eps = { { t = 10 }, { t = 1 } } },
                }
            end,
            sort = function(ctx) return ctx.item.name end,
            nodes = { "episode" },
        })
        item.tag("title", function(ctx) return ctx.item.name end)
        "#,
    )?;

    let lock = compile_lock(&env)?;
    let seasons = lock["album"]["nodes"]["item"].as_array().expect("seasons");

    assert_eq!(item_titles(&lock), ["S1", "S2"]);

    let episodes: Vec<Vec<Value>> = seasons
        .iter()
        .map(|season| {
            season["nodes"]["episode"]
                .as_array()
                .expect("episodes")
                .iter()
                .map(|episode| episode["tags"]["title"].clone())
                .collect()
        })
        .collect();

    assert_eq!(
        episodes,
        [vec![json!("1"), json!("10")], vec![json!("1"), json!("2")]]
    );

    Ok(())
}

/// A sort key never survives into the lock: only node primitives are written.
#[test]
fn node_sort_leaves_no_key_in_the_lock() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { n = 2 }, { n = 1 } } end,
            sort = function(ctx) return ctx.item.n end,
        })
        item.tag("title", function(ctx) return tostring(ctx.item.n) end)
        "#,
    )?;

    let raw = media::preview_lock_json(&env, "album", &env.library().join("A"))?;
    let lock: Value = serde_json::from_str(&raw)?;
    let keys: Vec<&String> = lock["album"]["nodes"]["item"][0]
        .as_object()
        .expect("object")
        .keys()
        .collect();

    assert_eq!(keys, ["tags"]);
    assert!(!raw.contains("sort"), "sort key leaked");

    Ok(())
}

/// Every malformed key fails the compile and names the node to fix.
#[test]
fn node_sort_rejects_invalid_keys_loudly() -> Result<()> {
    for (case, expression) in [
        ("nested table", "{ { 1 }, 2 }"),
        ("dictionary", "{ disc = 1 }"),
        ("zero index", "{ [0] = 1 }"),
        ("non-finite number", "0 / 0"),
        ("function", "function() end"),
    ] {
        let env = node_sort_run(&format!(
            r#"
            local item = d.node("item", {{
                select = function(_ctx) return {{ {{ title = "x" }} }} end,
                sort = function(_ctx) return {expression} end,
            }})
            "#
        ))?;

        let err = compile_lock(&env).expect_err(case);
        let message = err.to_string();
        assert!(message.contains("node 'item'"), "{case}: {message}");
    }

    Ok(())
}

/// Discovery refuses a relative `init` and a relative root `select` result,
/// even when the path exists beside the config directory.
///
/// This catches a load that resolves those paths through a hidden base.
#[test]
fn discovery_refuses_relative_init_and_selected_roots() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(
        r#"
        d.config({ storage = { cache = "../cache" }, mpd = { enabled = false } })
        d.media("album", {
            init = "../library",
            select = function() return {} end,
            id = function() return "x" end,
        })
        "#,
    )?;
    let Err(error) = media::media_engine(&env) else {
        panic!("a relative init must fail");
    };
    let message = format!("{error:#}");
    assert!(
        message.contains("init must be an absolute path: ../library"),
        "{message}"
    );

    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        d.media("album", {{
            init = "{lib}",
            select = function() return {{ "library/A" }} end,
            id = function() return "x" end,
        }})
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    let Err(error) = media::media_engine(&env) else {
        panic!("a relative selected root must fail");
    };
    let message = format!("{error:#}");
    for part in ["d.media 'album'", "select", "library/A"] {
        assert!(message.contains(part), "'{part}' missing from: {message}");
    }

    Ok(())
}

/// A relative Node `select` path fails the compile and names the Node owner,
/// the hook, and the raw path.
///
/// This catches a Node target that quietly joins the Entity root.
#[test]
fn relative_node_select_path_fails_the_compile() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function() return { "01.flac" } end,
        })
        "#,
    )?;
    env.write("library/A/01.flac", "audio")?;

    let Err(error) = compile_lock(&env) else {
        panic!("a relative Node path must fail");
    };
    let message = format!("{error:#}");
    for part in ["d.node 'item'", "select", "01.flac"] {
        assert!(message.contains(part), "'{part}' missing from: {message}");
    }

    Ok(())
}
