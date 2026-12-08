-- One album root with a physical `track` node and a virtual `bonus` node.
-- Storage paths are relative to this config dir, so the test can copy the
-- fixture into a TempDir and keep every write inside it.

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
track.object("info", function(_ctx)
    return { duration_milliseconds = 60000, duration_formatted = d.fmt.duration(60000) }
end)

local bonus = d.node("bonus", {
    select = function(_ctx)
        return { { title = "Virtual" } }
    end,
})
bonus.tag("title", function(ctx)
    return ctx.item.title
end)

local album = d.media("album", {
    init = "../library",
    select = function(dir)
        return d.fs.roots(dir, "album.toml")
    end,
    id = function(ctx)
        return ctx.tags.albumartist .. " - " .. ctx.tags.album
    end,
    nodes = { "track", "bonus" },
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).albumartist
end)
album.tag("genre", function(_ctx)
    -- The read is outside `ctx.path`, so it joins the config dir by hand.
    local external = d.fs.read_toml(
        d.fs.joinpath(REGISTRY.config_dir, "../external/genre.toml"))
    return external and external.genre
end)
album.object("info", function(_ctx)
    return { owned = true }
end)
album.image("main", function(ctx)
    return {
        edit = { fit = { "crop", 32, 32 }, filter = "lanczos" },
        sources = { image_file(ctx.path, "cover.png") },
    }
end)

d.library("library", {
    media = "album",
    label = "Library",
    match = function(_album)
        return true
    end,
})
d.filter("owned", {
    media = "album",
    label = "Owned",
    match = function(album)
        return album.objects.info.owned
    end,
})
d.grouper("genre", {
    media = "album",
    label = "Genre",
    select = function(album)
        return album.tags.genre
    end,
})
d.order("alpha", {
    media = "album",
    label = "A-Z",
    sort = function(album)
        return album.tags.album
    end,
})
d.shelf("recent", {
    media = "album",
    label = "Recent",
    match = function(_album)
        return true
    end,
    sort = function(album)
        return album.tags.date
    end,
})
d.cabinet("default", {
    media = "album",
    label = "Music",
    shelves = { "recent" },
    orders = { "alpha" },
})

-- Actions write a marker instead of launching a program, so a test can see
-- what ran without a terminal or a browser.
local function mark(name, ctx)
    local path = d.fs.joinpath(REGISTRY.config_dir, "../state/" .. name .. ".txt")
    local file = assert(io.open(path, "a"))
    local options = ctx.options and table.concat(ctx.options, ",") or ""
    if #ctx.targets == 0 then
        file:write("-|" .. options .. "\n")
    else
        for _, target in ipairs(ctx.targets) do
            file:write(target.media .. "|" .. options .. "\n")
        end
    end
    file:close()
end

d.action("open_folder", {
    label = "Open folder",
    run = function(ctx)
        mark("open_folder", ctx)
    end,
})
d.action("open_album", {
    label = "Open album",
    run = function(ctx)
        mark("open_album", ctx)
    end,
})
d.action("record", {
    label = "Record targets",
    run = function(ctx)
        local path = d.fs.joinpath(REGISTRY.config_dir, "../state/record.txt")
        local file = assert(io.open(path, "a"))
        for _, target in ipairs(ctx.targets) do
            file:write(target.media .. "|" .. target.id .. "|"
                .. table.concat(target.path, ".") .. "|"
                .. tostring(target.value ~= nil) .. "\n")
        end
        file:close()
    end,
})
d.action("fail", {
    label = "Fail",
    run = function(_ctx)
        error("the action raised")
    end,
})
