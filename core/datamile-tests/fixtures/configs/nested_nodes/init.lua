-- A three-level tree: album -> track -> chapter. Each level can carry its own
-- image, so `?depth=` and the image lookup both have something to drop or keep.

d.config({
    storage = { cache = "../cache", state = "../state" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

-- The named file under `dir`, or nil when it is missing.
local function image_file(dir, name)
    local path = d.fs.joinpath(dir, name)
    return d.fs.exists(path) and path or nil
end

local chapter = d.media.node("chapter", {
    select = function(ctx)
        return d.fs.dirs(ctx.path, { paths_only = true })
    end,
})
chapter.tag("title", function(ctx)
    return d.fs.basename(ctx.path)
end)
chapter.image("art", function(ctx)
    return { sources = { image_file(ctx.path, "art.png") } }
end)

local track = d.media.node("track", {
    select = function(ctx)
        return d.fs.dirs(ctx.path, { paths_only = true })
    end,
    nodes = { "chapter" },
})
track.tag("title", function(ctx)
    return d.fs.basename(ctx.path)
end)
track.image("cover", function(ctx)
    return { sources = { image_file(ctx.path, "cover.png") } }
end)

local album = d.media.root("album", {
    init = "../library",
    select = function(dir)
        return d.fs.roots(dir, "album.toml")
    end,
    id = function(ctx)
        return ctx.tags.album
    end,
    nodes = { "track" },
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.image("main", function(ctx)
    return { sources = { image_file(ctx.path, "cover.png") } }
end)
