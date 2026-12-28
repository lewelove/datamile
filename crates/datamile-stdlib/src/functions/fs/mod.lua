local M, H, N = ...

-- The only keys each option table accepts. A typo is an error, never a
-- silently ignored option.
local NORMALIZE_OPTS = { expand_env = true }
local ABSPATH_OPTS = { cwd = true }
local ROOTS_OPTS = { prune = true }
local FILES_OPTS = { recursive = true, ext = true, paths_only = true }
local DIRS_OPTS = { recursive = true, paths_only = true }

local function is_absolute(path)
    return path:sub(1, 1) == "/"
        or path:match("^//") ~= nil
        or path:match("^%a:[/\\]") ~= nil
end

-- Expands `$VAR` and `${VAR}`. A missing variable is left untouched.
local function expand_vars(path)
    local expanded = path:gsub("%$([%w_]+)", os.getenv)

    return expanded:gsub("%${([%w_]+)}", os.getenv)
end

-- Validates an option table against its allowed keys and returns it.
local function read_opts(opts, allowed)
    if opts == nil then
        return {}
    end

    H.assert_table(opts, "opts")

    for key in pairs(opts) do
        if not allowed[key] then
            error(string.format("opts: unknown key %q", tostring(key)))
        end
    end

    return opts
end

local function assert_bool(value, name)
    if value ~= nil then
        H.assert_type(value, name, "boolean")
    end
end

function M.basename(file)
    H.assert_type(file, "file", "string")

    if file == "" or file == "/" or file:sub(-1) == "/" then
        return ""
    end

    return file:match("[^/]+$") or ""
end

function M.dirname(file)
    H.assert_type(file, "file", "string")

    if file == "" then
        return "."
    end

    if file:match("^/+$") then
        return "/"
    end

    if file:sub(-1) == "/" then
        local trimmed = file:gsub("/+$", "")

        return trimmed == "" and "/" or trimmed
    end

    local dir = file:match("^(.*)/[^/]*$")
    if not dir then
        return "."
    end

    dir = dir:gsub("/+$", "")
    if dir == "" then
        return file:sub(1, 1) == "/" and "/" or "."
    end

    return dir
end

-- Collapses `//`, `.` and `..` lexically. `opts.expand_env` also expands
-- `$VAR`, `${VAR}` and a leading `~`; it defaults to true.
function M.normalize(path, opts)
    H.assert_type(path, "path", "string")

    local options = read_opts(opts, NORMALIZE_OPTS)
    assert_bool(options.expand_env, "opts.expand_env")

    if path == "" then
        return ""
    end

    local expanded = path
    if options.expand_env ~= false then
        expanded = N.expand_path(expand_vars(expanded))
    end

    local is_unc = expanded:match("^//[^/]") ~= nil
    local collapsed = expanded:gsub("//+", "/")
    local absolute = collapsed:sub(1, 1) == "/"
    local parts = {}

    for part in collapsed:gmatch("[^/]+") do
        if part == ".." then
            if #parts > 0 and parts[#parts] ~= ".." then
                table.remove(parts)
            elseif not absolute then
                parts[#parts + 1] = ".."
            end
        elseif part ~= "." then
            parts[#parts + 1] = part
        end
    end

    local prefix = ""
    if is_unc then
        prefix = "//"
    elseif absolute then
        prefix = "/"
    end

    local normalized = prefix .. table.concat(parts, "/")
    if normalized == "" then
        return absolute and "/" or "."
    end

    return normalized
end

function M.joinpath(...)
    local parts = {}
    local count = select("#", ...)

    for index = 1, count do
        local item = select(index, ...)
        if item ~= nil and item ~= "" then
            H.assert_type(item, "part", "string")
            parts[#parts + 1] = item
        end
    end

    if #parts == 0 then
        return ""
    end

    local joined = table.concat(parts, "/")
    local is_unc = joined:match("^//[^/]") ~= nil
    local collapsed = joined:gsub("//+", "/")

    if is_unc then
        return "/" .. collapsed
    end

    return collapsed
end

-- Resolves `path` against the execution working directory through the d.fs
-- path rule. `opts.cwd` sets the base.
function M.abspath(path, opts)
    H.assert_type(path, "path", "string")

    local options = read_opts(opts, ABSPATH_OPTS)
    if options.cwd ~= nil then
        H.assert_type(options.cwd, "opts.cwd", "string")
    end

    local base = nil
    if options.cwd ~= nil then
        local cwd = expand_vars(options.cwd)
        base = N.resolve(cwd)
    end

    local expanded = expand_vars(path)

    return N.resolve(expanded, base)
end

-- Returns the path of `target` below `base`, or nil when `target` is outside
-- it. It never returns a `..` segment. It works on the path text and does not
-- read the execution working directory, so mixed absolute and relative paths
-- return nil.
function M.relpath(base, target)
    H.assert_type(base, "base", "string")
    H.assert_type(target, "target", "string")

    local normalized_base = M.normalize(base)
    local normalized_target = M.normalize(target)

    if is_absolute(normalized_base) ~= is_absolute(normalized_target) then
        return nil
    end

    if normalized_base == normalized_target then
        return "."
    end

    if normalized_base == "/" then
        if normalized_target:sub(1, 1) == "/" then
            return normalized_target:sub(2)
        end

        return nil
    end

    local prefix = normalized_base .. "/"
    if normalized_target:sub(1, #prefix) == prefix then
        return normalized_target:sub(#prefix + 1)
    end

    return nil
end

-- Resolves `start` against the execution working directory and iterates its
-- absolute parent directories up to the filesystem root.
function M.parents(start)
    H.assert_type(start, "start", "string")

    if N.is_blank(start) then
        return function()
            return nil
        end
    end

    local resolved = N.resolve(start)

    return function(_, dir)
        local parent = M.dirname(dir)
        if parent and parent ~= dir and parent ~= "." then
            return parent
        end

        return nil
    end, nil, resolved
end

-- A marker names a path below the walked directory. `..` would climb out of it,
-- `.` would not compare as a path component, and a leading `/` would make
-- `join` ignore the directory.
local function validate_marker(marker)
    H.assert_type(marker, "marker", "string")

    if marker == "" or marker:sub(1, 1) == "/" then
        error(string.format("marker: invalid marker %q", marker))
    end

    for part in marker:gmatch("[^/]+") do
        if part == "." or part == ".." then
            error(string.format("marker: invalid marker %q", marker))
        end
    end
end

-- Returns the deduplicated marker list. The argument is one string or a flat
-- array of strings; a dict or a sparse array is an error.
local function marker_list(marker)
    if type(marker) == "string" then
        validate_marker(marker)

        return { marker }
    end

    H.assert_table(marker, "marker")

    local count = #marker
    if count == 0 then
        error("marker: expected at least one marker")
    end

    for key in pairs(marker) do
        local is_index = type(key) == "number"
            and key == math.floor(key)
            and key >= 1
            and key <= count

        if not is_index then
            error(string.format("marker: unexpected key %q", tostring(key)))
        end
    end

    local ordered = {}
    local seen = {}

    for index = 1, count do
        validate_marker(marker[index])

        if not seen[marker[index]] then
            seen[marker[index]] = true
            ordered[#ordered + 1] = marker[index]
        end
    end

    return ordered
end

-- Recursively finds directories holding any marker. `opts.prune` stops the
-- walk below a matched directory.
function M.roots(dir, marker, opts)
    H.assert_type(dir, "dir", "string")
    if N.is_blank(dir) then
        error("dir: expected a non-empty string")
    end

    local markers = marker_list(marker)
    local options = read_opts(opts, ROOTS_OPTS)
    assert_bool(options.prune, "opts.prune")

    return N.roots(dir, markers, options.prune == true)
end

-- Turns `opts.ext` into a list of extensions.
local function extension_list(ext)
    if ext == nil then
        return {}
    end

    if type(ext) == "string" then
        return { ext }
    end

    H.assert_table(ext, "opts.ext")

    local count = #ext
    for key in pairs(ext) do
        local is_index = type(key) == "number"
            and key == math.floor(key)
            and key >= 1
            and key <= count

        if not is_index then
            error(string.format("opts.ext: unexpected key %q", tostring(key)))
        end
    end

    local extensions = {}
    for index = 1, count do
        H.assert_type(ext[index], "opts.ext", "string")
        extensions[index] = ext[index]
    end

    return extensions
end

-- Replaces the entry tables with their `path` field.
local function entry_paths(entries)
    local paths = {}

    for index, entry in ipairs(entries) do
        paths[index] = entry.path
    end

    return paths
end

-- Files under `dir`, naturally sorted and stat-enriched in one walk.
function M.files(dir, opts)
    H.assert_type(dir, "dir", "string")

    local options = read_opts(opts, FILES_OPTS)
    assert_bool(options.recursive, "opts.recursive")
    assert_bool(options.paths_only, "opts.paths_only")

    local extensions = extension_list(options.ext)
    local entries = N.files(dir, options.recursive == true, extensions)

    if options.paths_only then
        return entry_paths(entries)
    end

    return entries
end

-- Subdirectories under `dir`, naturally sorted.
function M.dirs(dir, opts)
    H.assert_type(dir, "dir", "string")

    local options = read_opts(opts, DIRS_OPTS)
    assert_bool(options.recursive, "opts.recursive")
    assert_bool(options.paths_only, "opts.paths_only")

    local entries = N.dirs(dir, options.recursive == true)

    if options.paths_only then
        return entry_paths(entries)
    end

    return entries
end

return M
