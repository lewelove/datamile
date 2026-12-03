-- Two media types over one library. A dir may hold `album.toml` and
-- `book.toml`, and a `book` dir may sit inside an `album` dir.

d.config({
    storage = { cache = "../cache", state = "../state" },
    server = {
        host = "127.0.0.1",
        port = 0,
        allowed_origins = { "box.lan", "10.0.0.0/8" },
    },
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

local book = d.media.root("book", {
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

d.library("all", {
    media = "album",
    label = "All albums",
    match = function(_album)
        return true
    end,
})
d.library("books", {
    media = "book",
    label = "All books",
    match = function(_book)
        return true
    end,
})

local function mark(name, ctx)
    local path = d.fs.joinpath(REGISTRY.config_dir, "../state/" .. name .. ".txt")
    local file = assert(io.open(path, "a"))
    file:write((ctx.media or "-") .. "\n")
    file:close()
end

d.action("open_folder", {
    label = "Open folder",
    run = function(ctx)
        mark("open_folder", ctx)
    end,
})
d.action("open_album", {
    media = "album",
    label = "Open album",
    run = function(ctx)
        mark("open_album", ctx)
    end,
})
d.action("open_book", {
    media = "book",
    label = "Open book",
    run = function(ctx)
        mark("open_book", ctx)
    end,
})
d.action("open_any", {
    media = { "album", "book" },
    label = function(media)
        return media == "album" and "Open album" or "Open book"
    end,
    run = function(ctx)
        mark("open_any", ctx)
    end,
})
