-- One album root used by the hot-reload tests. `notes.txt` is never read, so
-- editing it must not recompile anything. The genre comes from
-- `../external/genre.toml`, an external dependency.

d.config({
    storage = { cache = "../cache", state = "../state" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

local track = d.media.node("track", {
    select = function(ctx)
        return d.fs.files(ctx.path, { ext = "flac", paths_only = true })
    end,
})
track.tag("title", function(ctx)
    return ctx.location.path
end)

local album = d.media.root("album", {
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
album.tag("genre", function(_ctx)
    local external = d.fs.read_toml(
        d.fs.joinpath(REGISTRY.config_dir, "../external/genre.toml"))
    return external and external.genre
end)

d.library("all", {
    media = "album",
    label = "All",
    match = function(album)
        return album.tags.album ~= nil
    end,
})

d.action("open_folder", {
    label = "Open folder",
    run = function(_ctx)
        return true
    end,
})
