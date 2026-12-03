-- Runtime plumbing shared by every domain: locate modules, then record every
-- script a config pulls in so hot reloads can watch them.

if not package.searchpath then
    package.searchpath = function(name, path)
        local sep = package.config:sub(1, 1)
        name = name:gsub("%.", sep)
        for c in package.path:gmatch("[^;]+") do
            local filename = c:gsub("%?", name)
            local f = io.open(filename, "r")
            if f then
                f:close()
                return filename
            end
        end
        return nil, "not found"
    end
end

-- Every chunk a config loads runs in one stable environment table, never in
-- the real `_G`. Reads fall back to the globals `init.lua` left behind and
-- writes land in a per-entity overlay. One entity therefore cannot see what
-- another entity wrote, and clearing that overlay is a constant-time swap.
--
-- A deleted global needs its own set: with only an overlay, `FOO = nil` would
-- remove the overlay key and the read would fall through to the config value.
local config = {}
local config_deleted = {}
local current = {}
local current_deleted = {}

local user_env

local function lookup(_, key)
    -- `_G` names this environment, never the real globals table. Answering it
    -- here instead of storing it means `_G = nil` cannot break the alias.
    if key == "_G" then
        return user_env
    end

    local value = current[key]
    if value ~= nil then
        return value
    end
    if current_deleted[key] then
        return nil
    end
    value = config[key]
    if value ~= nil then
        return value
    end
    if config_deleted[key] then
        return nil
    end
    return rawget(_G, key)
end

local function store(_, key, value)
    -- `_G` is reserved: a hook that assigns it would replace the environment
    -- for every later entity, so the assignment is dropped.
    if key == "_G" then
        return
    end

    if value == nil then
        current[key] = nil
        current_deleted[key] = true
    else
        current_deleted[key] = nil
        current[key] = value
    end
end

user_env = setmetatable({}, { __index = lookup, __newindex = store })
rawset(_G, "__DATAMILE_USER_ENV", user_env)

-- The globals `init.lua` wrote become the config baseline from here on.
function __DATAMILE_CONFIG_LOADED()
    config = current
    config_deleted = current_deleted
    current = {}
    current_deleted = {}
end

-- Drops every global a hook wrote, so the next entity starts from the config.
function __DATAMILE_CLEAR_ENTITY_ENV()
    current = {}
    current_deleted = {}
end

local original_loadfile = loadfile

local function record_and_load(filename, mode, env)
    if filename then
        __DATAMILE_RECORD_DEPENDENCY(filename)
    end

    local chunk, err = original_loadfile(filename, mode)
    if not chunk then
        return nil, err
    end

    -- A caller that names an environment keeps it; otherwise the chunk joins
    -- the isolated one, so a helper cannot leak a global.
    return setfenv(chunk, env or user_env)
end

_G.loadfile = function(filename, mode, env)
    return record_and_load(filename, mode, env)
end

_G.dofile = function(filename)
    local chunk, err = record_and_load(filename)
    if not chunk then
        error(err, 2)
    end

    return chunk()
end

local loaders = package.loaders or package.searchers
if loaders then
    -- Ahead of the stock Lua-file loader, which would run the module in the real
    -- `_G` and let a helper leak a global into the next entity.
    table.insert(loaders, 2, function(modname)
        local path = package.searchpath(modname, package.path)
        if not path then
            return "\n\tno file '" .. modname .. "'"
        end

        local chunk, err = record_and_load(path)
        if not chunk then
            error(err, 2)
        end

        return chunk
    end)
end
