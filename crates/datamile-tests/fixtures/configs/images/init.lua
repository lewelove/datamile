-- Image namespaces: a resized master, an untouched identity master and a
-- shared address. `album` and `book` read the same `cover.png`, so both point
-- at one image address and the daemon can rebuild a cold master from either.

d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
    -- No fixed worker count: a count this machine cannot run is a config
    -- error, and the render tests check output, not timing.
})

-- The named file under `dir`, or nil when it is missing.
local function image_file(dir, name)
    local path = d.fs.joinpath(dir, name)
    return d.fs.exists(path) and path or nil
end

local album = d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir)
        return d.fs.roots(dir, "album.toml")
    end,
    id = function(ctx)
        return ctx.tags.album
    end,
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.image("main", function(ctx)
    return {
        edit = { fit = { "crop", 16, 16 }, filter = "lanczos" },
        sources = { image_file(ctx.path, "cover.png") },
    }
end)
album.image("identity", function(ctx)
    return { sources = { image_file(ctx.path, "identity.png") } }
end)
album.image("wide", function(ctx)
    return {
        edit = { fit = { "inside", 5, 5 }, filter = "catmullrom" },
        sources = { image_file(ctx.path, "wide.png") },
    }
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
book.image("main", function(ctx)
    return {
        edit = { fit = { "crop", 16, 16 }, filter = "lanczos" },
        sources = { image_file(ctx.path, "cover.png") },
    }
end)
