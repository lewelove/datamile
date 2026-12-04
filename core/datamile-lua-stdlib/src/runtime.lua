-- Plumbing for a host that runs user scripts in an isolated environment.
--
-- The chunk receives `record_load` as its only argument: a Rust callback that
-- reports the path of every script the environment loads. It returns one
-- control table:
--
--   env     the table every user chunk runs in
--   promote makes the current globals the config baseline
--   reset   drops every global the last entity wrote
--
-- A chunk reads through two layers. `config` holds what the config file wrote,
-- and `current` holds what the running entity wrote. A deleted key needs its
-- own set: with only an overlay, `FOO = nil` would remove the overlay key and
-- the read would fall through to the config value.
--
-- Only plain assignments are tracked. A chunk that writes with
-- `rawset(_G, ...)` bypasses the overlay, and that key survives a reset.

local record_load = ...

if not package.searchpath then
    package.searchpath = function(name, path)
        local sep = package.config:sub(1, 1)
        name = name:gsub("%.", sep)

        for candidate in path:gmatch("[^;]+") do
            local filename = candidate:gsub("%?", function()
                return name
            end)

            local handle = io.open(filename, "r")
            if handle then
                handle:close()
                return filename
            end
        end

        return nil, "not found"
    end
end

local config = {}
local config_deleted = {}
local current = {}
local current_deleted = {}

-- Modules the running entity loaded through `require`. A reset removes them
-- from `package.loaded`, because their globals lived in the overlay that is
-- about to be dropped.
local current_modules = {}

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
    -- `_G` is reserved: a chunk that assigns it would replace the environment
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

local control = {
    env = user_env,

    promote = function()
        config = current
        config_deleted = current_deleted
        current = {}
        current_deleted = {}

        -- The modules `init.lua` loaded keep their `package.loaded` entry: their
        -- globals are now part of the config baseline.
        current_modules = {}
    end,

    reset = function()
        for name in pairs(current_modules) do
            package.loaded[name] = nil
        end

        current_modules = {}
        current = {}
        current_deleted = {}
    end,
}

local original_loadfile = loadfile

local function record_and_load(filename, mode, env)
    if filename then
        record_load(filename)
    end

    local chunk, err = original_loadfile(filename, mode)
    if not chunk then
        return nil, err
    end

    -- A caller that names an environment keeps it. Otherwise the chunk joins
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
    -- Ahead of the stock Lua-file loader, which would run the module in the
    -- real `_G` and let a helper leak a global into the next entity.
    table.insert(loaders, 2, function(modname)
        local path = package.searchpath(modname, package.path)
        if not path then
            return "\n\tno file '" .. modname .. "'"
        end

        local chunk, err = record_and_load(path)
        if not chunk then
            error(err, 2)
        end

        current_modules[modname] = true

        return chunk
    end)
end

return control
