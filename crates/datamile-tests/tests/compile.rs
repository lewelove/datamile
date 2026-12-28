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

/// One root with a custom `ctx` hook body.
fn root_ctx_run(body: &str) -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            ctx = function(ctx) {body} end,
            id = function(_ctx) return "a" end,
        }})
        album.tag("ctx_seen", function(ctx) return tostring(ctx.seen) end)
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    Ok(env)
}

/// One root with an `item` node whose `ctx` hook body is supplied.
fn node_ctx_run(node_body: &str) -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local item = d.node("item", {{
            select = function(_ctx) return {{ {{ x = 1 }} }} end,
            ctx = function(ctx) {node_body} end,
        }})
        item.tag("shape", function(ctx)
            return tostring(ctx.custom) .. "|" .. tostring(ctx.parent.custom)
                .. "|" .. tostring(ctx.node_only)
                .. "|" .. tostring(ctx.location ~= nil)
                .. "|" .. tostring(ctx.item ~= nil)
        end)
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            ctx = function(ctx) ctx.custom = "parent" end,
            id = function(_ctx) return "a" end,
            nodes = {{ "item" }},
        }})
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;
    Ok(env)
}

/// One root whose `id` and object hooks both fail, to check force order.
fn root_id_error_run() -> Result<TestEnv> {
    let env = TestEnv::blank()?;
    env.add_album("A", &[])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function(_ctx) error("id failed") end,
        }})
        album.object("a", function() error("object failed") end)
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
        ["id", "location", "tags", "info", "images", "nodes"]
    );
    assert_eq!(keys(&lock["album"]["location"]), ["kind", "path"]);
    assert_eq!(
        keys(&lock["album"]["nodes"]["track"][0]),
        ["location", "tags", "info"]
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

/// Tag hook results must be non-empty text strings or non-empty string lists.
/// The error names the media owner, tag field, and broken rule.
///
/// This catches a compile that accepts empty or mixed scalar tags or reports a
/// vague shape error.
#[test]
fn compile_rejects_bad_tag_values_naming_owner_and_field() -> Result<()> {
    let cases = [
        (r#"return """#, "tag values must not be empty"),
        (r"return {}", "tag values must not be empty"),
        (r"return d.tbl.empty_dict()", "tag values must not be empty"),
        (r#"return { "a", "" }"#, "tag values must not be empty"),
        (r"return 1", "tag values must be strings or string lists"),
        (r"return true", "tag values must be strings or string lists"),
        (
            r"return { a = 1 }",
            "tag values must be strings or string lists",
        ),
        (
            r#"return { 1, "two" }"#,
            "tag values must be strings or string lists",
        ),
        (
            r"return 0 / 0",
            "tag values must be strings or string lists",
        ),
    ];

    for (body, reason) in cases {
        let env = album_run(&format!(r#"album.tag("bad", function() {body} end)"#))?;
        let error = compile_lock(&env).expect_err("bad tag must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.media 'album'"), "{body}: {message}");
        assert!(message.contains("tags.bad"), "{body}: {message}");
        assert!(message.contains(reason), "{body}: {message}");
    }

    Ok(())
}

/// A bad tag value on a node names the node owner and tag field.
///
/// This catches a node tag check that reports only the media root or no field.
#[test]
fn compile_rejects_bad_node_tag_naming_node_owner() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
        })
        item.tag("bad", function() return 1 end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("bad node tag must fail");
    let message = format!("{error:#}");

    assert!(message.contains("d.node 'item'"), "{message}");
    assert!(message.contains("tags.bad"), "{message}");
    assert!(
        message.contains("tag values must be strings or string lists"),
        "{message}"
    );

    Ok(())
}

/// A one-item tag list from a hook stays a list in the Lock.
///
/// This catches a compile step that flattens one-item lists to scalar text.
#[test]
fn compile_keeps_a_one_item_tag_list() -> Result<()> {
    let env = album_run(r#"album.tag("solo", function() return { "only" } end)"#)?;
    let lock = compile_lock(&env)?;

    assert_eq!(lock["album"]["tags"]["solo"], json!(["only"]));

    Ok(())
}

/// Info hooks write values between tags and objects, omit nil results, and are
/// readable by the id and node sort hooks.
#[test]
fn compile_writes_info_between_tags_and_objects_and_omits_nil() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &["02.flac", "01.flac"])?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local track = d.node("track", {{
            select = function(ctx)
                return d.fs.files(ctx.path, {{ ext = "flac", paths_only = true }})
            end,
            sort = function(ctx) return ctx.info.tracknumber end,
        }})
        track.tag("title", function(ctx)
            return ctx.location.path:match("([^/]+)$")
        end)
        track.info("tracknumber", function(ctx)
            if ctx.location.path:match("01%.flac$") then return 1 end
            return 2
        end)
        track.info("flag", function() return true end)
        track.info("omitted", function() return nil end)

        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function(ctx) return "album-" .. tostring(ctx.info.year) end,
            nodes = {{ "track" }},
        }})
        album.tag("album", function(ctx)
            return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
        end)
        album.info("year", function() return 1992 end)
        album.info("labels", function() return {{ "Warp", "Sire" }} end)
        album.info("ratio", function() return 1.5 end)
        album.info("omitted", function() return nil end)
        album.object("meta", function() return {{ owned = true }} end)
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;

    let lock = compile_lock(&env)?;
    let album = &lock["album"];

    assert_eq!(album["id"], json!("album-1992"));
    assert_eq!(
        album["info"],
        json!({"labels": ["Warp", "Sire"], "ratio": 1.5, "year": 1992})
    );
    assert!(album["info"].get("omitted").is_none());

    let keys: Vec<&str> = album
        .as_object()
        .expect("album object")
        .keys()
        .map(String::as_str)
        .collect();
    let position = |name: &str| keys.iter().position(|key| *key == name).expect(name);
    assert!(position("tags") < position("info"));
    assert!(position("info") < position("objects"));

    let tracks = album["nodes"]["track"].as_array().expect("tracks");
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0]["info"]["tracknumber"], json!(1));
    assert_eq!(tracks[0]["info"]["flag"], json!(true));
    assert!(tracks[0]["info"].get("omitted").is_none());
    assert!(tracks[0]["tags"].get("title").is_some());
    let track_keys: Vec<&str> = tracks[0]
        .as_object()
        .expect("track object")
        .keys()
        .map(String::as_str)
        .collect();
    assert!(
        track_keys.iter().position(|key| *key == "tags")
            < track_keys.iter().position(|key| *key == "info")
    );

    Ok(())
}

/// A second call for one method and name replaces the earlier hook, and one
/// name can live in several method maps.
#[test]
fn compile_replaces_same_method_hooks_and_keeps_cross_method_names() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &["01.flac"])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.write_config(&format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        local album = d.media("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function() return "a" end,
        }})
        album.info("value", function() return 1 end)
        album.info("value", function() return 2 end)
        album.tag("same", function() return "tag" end)
        album.info("same", function() return 3 end)
        album.object("same", function() return {{ ok = true }} end)
        album.image("main", function() return nil end)
        album.image("main", function(ctx)
            return {{ sources = ctx.path .. "/cover.png" }}
        end)
        "#,
        cache = env.cache().display(),
        lib = env.library().display(),
    ))?;

    let lock = compile_lock(&env)?;
    let album = &lock["album"];

    assert_eq!(album["info"]["value"], json!(2));
    assert_eq!(album["info"]["same"], json!(3));
    assert_eq!(album["tags"]["same"], json!("tag"));
    assert_eq!(album["objects"]["same"], json!({"ok": true}));
    assert_eq!(album["images"]["main"].as_array().expect("images").len(), 1);

    Ok(())
}

/// A tag, info, or object hook reads any other field of the same Entity
/// regardless of declaration order.
///
/// This catches a field resolver that depends on declaration order or keeps
/// separate maps from reading each other.
#[test]
fn compile_fields_cross_read_across_maps() -> Result<()> {
    let env = album_run(
        r#"
        album.tag("a", function(ctx) return tostring(ctx.info.b) end)
        album.info("b", function(ctx) return ctx.objects.c + 1 end)
        album.object("c", function(_ctx) return 41 end)
        "#,
    )?;
    let lock = compile_lock(&env)?;
    let album = &lock["album"];

    assert_eq!(album["tags"]["a"], json!("42"));
    assert_eq!(album["info"]["b"], json!(42));
    assert_eq!(album["objects"]["c"], json!(41));

    Ok(())
}

/// Each field hook runs once per Entity and caches its result, including a
/// nil result that leaves the field out of the Lock.
///
/// This catches a hook that reruns on every read or loses a cached nil.
#[test]
fn compile_field_hooks_run_once_and_cache_nil() -> Result<()> {
    let env = album_run(
        r#"
        local counts = { once = 0, missing = 0 }
        album.tag("once", function()
            counts.once = counts.once + 1
            return tostring(counts.once)
        end)
        album.tag("reader", function(ctx)
            return tostring(ctx.tags.once) .. ":" .. tostring(ctx.tags.once)
        end)
        album.tag("missing", function()
            counts.missing = counts.missing + 1
            return nil
        end)
        album.tag("nil_reader", function(ctx)
            return tostring(ctx.tags.missing) .. ":"
                .. tostring(ctx.tags.missing) .. ":" .. counts.missing
        end)
        "#,
    )?;
    let lock = compile_lock(&env)?;
    let tags = &lock["album"]["tags"];

    assert_eq!(tags["once"], json!("1"));
    assert_eq!(tags["reader"], json!("1:1"));
    assert_eq!(tags["nil_reader"], json!("nil:nil:1"));
    assert!(tags.get("missing").is_none());

    Ok(())
}

/// Reading a table field returns a fresh copy, so a hook can mutate its copy
/// without changing the cached value or the Lock data.
///
/// This catches a resolver that hands out its cached table directly.
#[test]
fn compile_table_reads_return_fresh_copies() -> Result<()> {
    let env = album_run(
        r#"
        album.tag("tag_list", function() return { "a", "b" } end)
        album.info("info_list", function() return { "a", "b" } end)
        album.object("tree", function()
            return { nested = { value = "original" } }
        end)
        album.tag("mutate", function(ctx)
            local tag = ctx.tags.tag_list
            tag[1] = "x"
            local info = ctx.info.info_list
            info[1] = "x"
            local object = ctx.objects.tree
            object.nested.value = "x"
            return table.concat({
                tag[1],
                info[1],
                object.nested.value,
                ctx.tags.tag_list[1],
                ctx.info.info_list[1],
                ctx.objects.tree.nested.value,
            }, "|")
        end)
        "#,
    )?;
    let lock = compile_lock(&env)?;
    let album = &lock["album"];

    assert_eq!(album["tags"]["mutate"], json!("x|x|x|a|a|original"));
    assert_eq!(album["tags"]["tag_list"], json!(["a", "b"]));
    assert_eq!(album["info"]["info_list"], json!(["a", "b"]));
    assert_eq!(
        album["objects"]["tree"]["nested"]["value"],
        json!("original")
    );

    Ok(())
}

/// A self read reports the repeated field at both ends of the cycle chain.
///
/// This catches a cycle detector that follows the field forever or drops the
/// field name from the message.
#[test]
fn compile_reports_a_self_field_cycle() -> Result<()> {
    let env = album_run(r#"album.tag("self", function(ctx) return ctx.tags.self end)"#)?;
    let error = compile_lock(&env).expect_err("self read must fail");
    let message = format!("{error:#}");

    assert!(
        message.contains("cyclic field dependency: tags.self -> tags.self"),
        "{message}"
    );

    Ok(())
}

/// A cycle across tag, info, and object maps reports the full field chain.
///
/// This catches a per-map stack that misses a cross-map cycle or reports an
/// incomplete chain.
#[test]
fn compile_reports_a_cross_map_field_cycle() -> Result<()> {
    let env = album_run(
        r#"
        album.tag("c", function(ctx) return ctx.objects.a end)
        album.info("b", function(ctx) return ctx.tags.c end)
        album.object("a", function(ctx) return ctx.info.b end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("cycle must fail");
    let message = format!("{error:#}");

    assert!(
        message
            .contains("cyclic field dependency: tags.c -> objects.a -> info.b -> tags.c"),
        "{message}"
    );

    Ok(())
}

/// An undeclared field read names the owner, map, and name; a write into a
/// computed map fails with the same owner and field.
///
/// This catches a proxy that returns nil for typos or accepts writes into
/// computed fields.
#[test]
fn compile_rejects_undeclared_reads_and_map_writes() -> Result<()> {
    let env =
        album_run(r#"album.tag("bad", function(ctx) return ctx.tags.missing end)"#)?;
    let error = compile_lock(&env).expect_err("undeclared read must fail");
    let message = format!("{error:#}");
    assert!(message.contains("d.media 'album'"), "{message}");
    assert!(message.contains("tags.missing"), "{message}");

    let env = album_run(r#"album.tag("bad", function(ctx) ctx.tags.missing = "x" end)"#)?;
    let error = compile_lock(&env).expect_err("map write must fail");
    let message = format!("{error:#}");
    assert!(message.contains("d.media 'album'"), "{message}");
    assert!(message.contains("tags.missing"), "{message}");
    assert!(message.contains("cannot write"), "{message}");

    Ok(())
}

/// A Node field read error names the node owner, map, and field.
///
/// This catches a Node map that reports the media owner or misses the field
/// name on an undeclared read.
#[test]
fn compile_rejects_undeclared_node_reads() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
        })
        item.tag("bad", function(ctx) return ctx.info.missing end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("undeclared node read must fail");
    let message = format!("{error:#}");

    assert!(message.contains("d.node 'item'"), "{message}");
    assert!(message.contains("info.missing"), "{message}");

    Ok(())
}

/// The three computed maps and a Node `parent` are reserved context names.
///
/// This catches a context table that lets a hook overwrite a computed map or
/// the parent link.
#[test]
fn compile_reserves_context_field_names() -> Result<()> {
    for reserved in ["tags", "info", "objects"] {
        let env = root_ctx_run(&format!("ctx.{reserved} = {{}}"))?;
        let error = compile_lock(&env).expect_err("reserved write must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.media 'album'"), "{reserved}: {message}");
        assert!(message.contains(reserved), "{reserved}: {message}");
        assert!(message.contains("reserved"), "{reserved}: {message}");
    }

    for reserved in ["tags", "info", "objects", "parent"] {
        let env = node_ctx_run(&format!("ctx.{reserved} = {{}}"))?;
        let error = compile_lock(&env).expect_err("reserved node write must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.node 'item'"), "{reserved}: {message}");
        assert!(message.contains(reserved), "{reserved}: {message}");
        assert!(message.contains("reserved"), "{reserved}: {message}");
    }

    Ok(())
}

/// `pairs` forces every declared field in the map, yields only present values,
/// and gives copies that cannot change the cache.
///
/// This catches a `pairs` path that skips unread hooks, yields nil fields, or
/// exposes the cached table.
#[test]
fn compile_pairs_forces_fields_and_yields_copies() -> Result<()> {
    let env = album_run(
        r#"
        local calls = { z = 0 }
        album.info("list", function() return { "a", "b" } end)
        album.info("empty", function() return nil end)
        album.info("z", function()
            calls.z = calls.z + 1
            return "Z"
        end)
        album.tag("scan", function(ctx)
            local parts = {}
            for key, value in pairs(ctx.info) do
                if key == "list" then
                    value[1] = "changed"
                    table.insert(parts, key .. "=" .. value[1])
                else
                    table.insert(parts, key .. "=" .. tostring(value) .. ":" .. calls.z)
                end
            end
            table.sort(parts)
            return table.concat(parts, ",") .. "|" .. ctx.info.list[1]
        end)
        "#,
    )?;
    let lock = compile_lock(&env)?;
    let album = &lock["album"];

    assert_eq!(album["tags"]["scan"], json!("list=changed,z=Z:1|a"));
    assert!(album["info"].get("empty").is_none());
    assert_eq!(album["info"]["list"], json!(["a", "b"]));

    Ok(())
}

/// A Node context starts with `parent`, `path`, optional `location`, and
/// optional `item`; parent custom fields stay on `parent`.
///
/// This catches a Node context that copies parent fields directly or drops a
/// starting field.
#[test]
fn compile_node_context_starts_with_expected_fields() -> Result<()> {
    let env = node_ctx_run("ctx.node_only = 'node'")?;
    let lock = compile_lock(&env)?;
    let item = &lock["album"]["nodes"]["item"][0];

    assert_eq!(item["tags"]["shape"], json!("nil|parent|node|false|true"));

    Ok(())
}

/// The root context hook runs before the computed maps exist, and the root
/// force steps visit tags, info, id, and objects in that order.
///
/// This catches visible maps during `ctx` or a force order where a later map
/// reports an error before an earlier step.
#[test]
fn compile_root_force_order_and_absent_context_maps() -> Result<()> {
    let env = root_ctx_run(
        "ctx.seen = tostring(ctx.tags) .. '|' .. tostring(ctx.info) .. '|' .. tostring(ctx.objects)",
    )?;
    let lock = compile_lock(&env)?;
    assert_eq!(lock["album"]["tags"]["ctx_seen"], json!("nil|nil|nil"));

    let env = album_run(
        r#"
        album.tag("b", function() error("tag b failed") end)
        album.tag("a", function() error("tag a failed") end)
        album.info("a", function() error("info a failed") end)
        album.object("a", function() error("object a failed") end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("tag error must win");
    let message = format!("{error:#}");
    assert!(message.contains("tag a failed"), "{message}");
    assert!(!message.contains("tag b failed"), "{message}");
    assert!(!message.contains("info a failed"), "{message}");

    let env = album_run(
        r#"
        album.info("b", function() error("info b failed") end)
        album.info("a", function() error("info a failed") end)
        album.object("a", function() error("object a failed") end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("info error must win");
    let message = format!("{error:#}");
    assert!(message.contains("info a failed"), "{message}");
    assert!(!message.contains("info b failed"), "{message}");
    assert!(!message.contains("object a failed"), "{message}");

    let env = root_id_error_run()?;
    let error = compile_lock(&env).expect_err("id error must win");
    let message = format!("{error:#}");
    assert!(message.contains("id failed"), "{message}");
    assert!(!message.contains("object failed"), "{message}");

    Ok(())
}

/// Node force steps visit tags, info, objects, and sort in that order, with
/// names in byte-string order inside each map.
///
/// This catches a Node order where sort or objects runs before tags and info,
/// or names do not force in byte order.
#[test]
fn compile_node_force_order_is_deterministic() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
        })
        item.tag("b", function() error("tag b failed") end)
        item.tag("a", function() error("tag a failed") end)
        item.object("a", function() error("object failed") end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("node tag error must win");
    let message = format!("{error:#}");
    assert!(message.contains("tag a failed"), "{message}");
    assert!(!message.contains("tag b failed"), "{message}");
    assert!(!message.contains("object failed"), "{message}");

    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
            sort = function(_ctx) error("sort failed") end,
        })
        item.info("b", function() error("info b failed") end)
        item.info("a", function() error("info a failed") end)
        item.object("a", function() error("object failed") end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("node info error must win");
    let message = format!("{error:#}");
    assert!(message.contains("info a failed"), "{message}");
    assert!(!message.contains("info b failed"), "{message}");
    assert!(!message.contains("object failed"), "{message}");
    assert!(!message.contains("sort failed"), "{message}");

    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
            sort = function(_ctx) error("sort failed") end,
        })
        item.object("a", function() error("object failed") end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("node object error must win");
    let message = format!("{error:#}");
    assert!(message.contains("object failed"), "{message}");
    assert!(!message.contains("sort failed"), "{message}");

    Ok(())
}

/// Object hook results keep empty strings, arrays, and objects, and nested
/// object keys sort in byte order.
///
/// This catches conversion that drops empty values or turns an empty array
/// into an empty object.
#[test]
fn compile_objects_preserve_empty_values_and_sort_keys() -> Result<()> {
    let env = album_run(
        r#"
        album.object("tree", function()
            return {
                z = 1,
                a = "",
                empty_list = {},
                empty_object = d.tbl.empty_dict(),
                nested = { z = 2, a = { b = 1, a = 2 } },
            }
        end)
        album.tag("shape", function(ctx)
            local tree = ctx.objects.tree
            return tostring(d.tbl.islist(tree.empty_list))
                .. "|" .. tostring(d.tbl.islist(tree.empty_object))
        end)
        "#,
    )?;
    let lock = compile_lock(&env)?;
    let tree = &lock["album"]["objects"]["tree"];

    assert_eq!(lock["album"]["tags"]["shape"], json!("true|false"));
    assert_eq!(tree["a"], json!(""));
    assert_eq!(tree["empty_list"], json!([]));
    assert_eq!(tree["empty_object"], json!({}));
    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };
    assert_eq!(
        keys(tree),
        ["a", "empty_list", "empty_object", "nested", "z"]
    );
    assert_eq!(keys(&tree["nested"]), ["a", "z"]);
    assert_eq!(keys(&tree["nested"]["a"]), ["a", "b"]);

    Ok(())
}

/// A non-finite number in an object hook result fails with the object shape
/// error before value conversion and names the owner and field.
///
/// This catches a non-finite value that becomes null or hits the generic
/// conversion error instead of the object shape error.
#[test]
fn compile_rejects_non_finite_object_numbers_naming_field() -> Result<()> {
    for body in [
        r"return { nested = { value = 0 / 0 } }",
        r"return { value = 1 / 0 }",
    ] {
        let env = album_run(&format!(r#"album.object("bad", function() {body} end)"#))?;
        let error = compile_lock(&env).expect_err("non-finite object must fail");
        let message = format!("{error:#}");

        assert!(message.contains("d.media 'album'"), "{body}: {message}");
        assert!(message.contains("objects.bad"), "{body}: {message}");
        assert!(
            message.contains("object numbers must be finite"),
            "{body}: {message}"
        );
        assert!(
            !message.contains("cannot encode a non-finite"),
            "{body}: {message}"
        );
    }

    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
        })
        item.object("bad", function() return { value = 0 / 0 } end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("non-finite node object must fail");
    let message = format!("{error:#}");
    assert!(message.contains("d.node 'item'"), "{message}");
    assert!(message.contains("objects.bad"), "{message}");
    assert!(
        message.contains("object numbers must be finite"),
        "{message}"
    );

    Ok(())
}

/// A recursive object hook table fails conversion naming the owner and field
/// instead of overflowing the stack.
///
/// This catches a value walk without a recursion guard.
#[test]
fn compile_rejects_recursive_object_tables_naming_field() -> Result<()> {
    let env = album_run(
        r#"
        album.object("bad", function()
            local value = { name = "loop" }
            value.self = value
            return value
        end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("recursive object must fail");
    let message = format!("{error:#}");

    assert!(message.contains("d.media 'album'"), "{message}");
    assert!(message.contains("objects.bad"), "{message}");
    assert!(message.contains("recursive table"), "{message}");

    Ok(())
}

/// A conversion failure in an object hook result names the owner and field.
///
/// This catches a raw conversion error that does not say which object field
/// failed.
#[test]
fn compile_rejects_object_conversion_failures_naming_field() -> Result<()> {
    let env = album_run(
        r#"album.object("bad", function() return { fn = function() end } end)"#,
    )?;
    let error = compile_lock(&env).expect_err("function value must fail");
    let message = format!("{error:#}");

    assert!(message.contains("d.media 'album'"), "{message}");
    assert!(message.contains("objects.bad"), "{message}");
    assert!(
        message.contains("cannot encode a function value"),
        "{message}"
    );

    Ok(())
}

/// Invalid Info hook results fail naming the media owner, the field, and the
/// broken rule.
#[test]
fn compile_rejects_bad_info_values_naming_owner_and_field() -> Result<()> {
    let cases = [
        (r#"return """#, "must not be empty"),
        (r"return {}", "must not be empty"),
        (r"return { nested = 1 }", "nested tables"),
        (r"return { 1, { a = 2 } }", "nested tables"),
        (r#"return { 1, "a" }"#, "homogeneous"),
        (r"return 0 / 0", "finite"),
        (r"return 1 / 0", "finite"),
        (r"return 9223372036854775808", "i64 range"),
    ];

    for (body, reason) in cases {
        let env = album_run(&format!(r#"album.info("bad", function() {body} end)"#))?;
        let error = compile_lock(&env).expect_err("bad info must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.media 'album'"), "{body}: {message}");
        assert!(message.contains("info.bad"), "{body}: {message}");
        assert!(message.contains(reason), "{body}: {message}");
    }

    Ok(())
}

/// A bad Info value on a node names the node owner and field.
#[test]
fn compile_rejects_bad_node_info_naming_node_owner() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx) return { { x = 1 } } end,
        })
        item.info("bad", function() return { 1, "a" } end)
        "#,
    )?;
    let error = compile_lock(&env).expect_err("bad node info must fail");
    let message = format!("{error:#}");

    assert!(message.contains("d.node 'item'"), "{message}");
    assert!(message.contains("info.bad"), "{message}");
    assert!(message.contains("homogeneous"), "{message}");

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

/// A numeric info key orders nodes by value, and `sort` sees both the info and
/// the lazy objects computed before it runs.
#[test]
fn node_sort_orders_numeric_scalars() -> Result<()> {
    let env = node_sort_run(
        r#"
        local item = d.node("item", {
            select = function(_ctx)
                return { { n = 2 }, { n = 10 }, { n = 1 } }
            end,
            sort = function(ctx) return ctx.objects.meta.rank end,
        })
        item.tag("title", function(ctx) return tostring(ctx.item.n) end)
        item.info("n", function(ctx) return ctx.item.n end)
        item.object("meta", function(ctx) return { rank = ctx.info.n } end)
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
        item.tag("title", function(ctx)
            if type(ctx.item.t) == "string" then
                return ctx.item.t
            end
            return nil
        end)
        item.object("meta", function(_ctx) return { seen = true } end)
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
