local H = ...

local M = {}

-- The only key `contains` accepts in its `opts` table.
local CONTAINS_OPTS = { predicate = true }

-- Key types `spairs` can order, lowest rank first. Any other key type has no
-- stable order, so `spairs` refuses it instead of guessing.
local SCALAR_RANK = { number = 1, string = 2, boolean = 3 }

-- One resolver per merge mode. `extend`/`deep_extend` accept a mode name or a
-- custom function, and both end up as one resolver call per key.
local RESOLVERS = {
    error = function(key, existing, value)
        if existing ~= nil then
            error(string.format("key found in more than one map: %s", tostring(key)))
        end

        return value
    end,

    keep = function(_, existing, value)
        if existing ~= nil then
            return existing
        end

        return value
    end,

    force = function(_, _, value)
        return value
    end,
}

local function resolver_for(behavior)
    if type(behavior) == "function" then
        return behavior
    end

    if type(behavior) ~= "string" then
        error(string.format("behavior: expected string or function, got %s", type(behavior)))
    end

    local resolver = RESOLVERS[behavior]
    if not resolver then
        error(string.format("behavior: unknown mode %q", behavior))
    end

    return resolver
end

-- Merges `...` with `resolver`. A nested map merges into another map in deep
-- mode. A list is a value: merging `{ 1, 2 }` replaces the target, it does not
-- concatenate.
local function tbl_extend(resolver, deep, ...)
    local count = select("#", ...)
    local merged = {}

    if count > 0 then
        H.inherit_marker((select(1, ...)), merged)
    end

    for i = 1, count do
        local source = select(i, ...)
        if source ~= nil then
            H.assert_table(source, "source")

            for key, value in pairs(source) do
                if deep and H.is_dict(value) and H.is_dict(merged[key]) then
                    merged[key] = tbl_extend(resolver, true, merged[key], value)
                else
                    merged[key] = resolver(key, merged[key], value)
                end
            end
        end
    end

    return merged
end

function M.extend(behavior, ...)
    return tbl_extend(resolver_for(behavior), false, ...)
end

function M.deep_extend(behavior, ...)
    return tbl_extend(resolver_for(behavior), true, ...)
end

-- Reads the `contains` options. `opts` accepts only `{ predicate = true }`.
local function contains_predicate(opts)
    if opts == nil then
        return false
    end

    H.assert_table(opts, "opts")

    for key in pairs(opts) do
        if not CONTAINS_OPTS[key] then
            error(string.format("opts: unknown key %q", tostring(key)))
        end
    end

    if opts.predicate ~= nil then
        H.assert_type(opts.predicate, "opts.predicate", "boolean")
    end

    return opts.predicate == true
end

-- Returns true when a value, or a value accepted by `value` as a predicate,
-- appears in the map. A non-table is not a map, so it contains nothing.
function M.contains(tbl, value, opts)
    local use_predicate = contains_predicate(opts)

    if use_predicate then
        H.assert_type(value, "value", "function")
    end

    if type(tbl) ~= "table" then
        return false
    end

    for _, item in pairs(tbl) do
        if use_predicate then
            if value(item) then
                return true
            end
        elseif item == value then
            return true
        end
    end

    return false
end

-- Keeps the entries `fn(value, key)` accepts, with their keys.
function M.filter(tbl, fn)
    H.assert_table(tbl, "tbl")
    H.assert_type(fn, "fn", "function")

    local out = H.inherit_marker(tbl, {})

    for key, value in pairs(tbl) do
        if fn(value, key) then
            out[key] = value
        end
    end

    return out
end

-- Replaces every value with `fn(value, key)`, keeping the keys. A `nil` result
-- drops that entry.
function M.map(tbl, fn)
    H.assert_table(tbl, "tbl")
    H.assert_type(fn, "fn", "function")

    local out = H.inherit_marker(tbl, {})

    for key, value in pairs(tbl) do
        out[key] = fn(value, key)
    end

    return out
end

function M.keys(tbl)
    H.assert_table(tbl, "tbl")

    local keys = {}

    for key in pairs(tbl) do
        keys[#keys + 1] = key
    end

    return keys
end

function M.values(tbl)
    H.assert_table(tbl, "tbl")

    local values = {}

    for _, value in pairs(tbl) do
        values[#values + 1] = value
    end

    return values
end

function M.count(tbl)
    H.assert_table(tbl, "tbl")

    local total = 0

    for _ in pairs(tbl) do
        total = total + 1
    end

    return total
end

function M.isempty(tbl)
    if type(tbl) ~= "table" then
        return false
    end

    return next(tbl) == nil
end

function M.islist(tbl)
    return H.islist(tbl)
end

-- Returns a new table marked as an empty map, so JSON and TOML encode it as
-- `{}` instead of `[]`.
function M.empty_dict()
    return setmetatable({}, H.empty_dict_mt)
end

-- Returns a new `{ [value] = key }` map. A value that appears twice is an
-- error, because one of the two keys would be lost.
function M.invert(tbl)
    H.assert_table(tbl, "tbl")

    local inverted = H.inherit_marker(tbl, {})

    for key, value in pairs(tbl) do
        if inverted[value] ~= nil then
            error(
                string.format(
                    "invert: value %s already maps to %s, cannot add %s",
                    tostring(value),
                    tostring(inverted[value]),
                    tostring(key)
                )
            )
        end

        inverted[value] = key
    end

    return inverted
end

function M.copy(tbl)
    H.assert_table(tbl, "tbl")

    local out = {}
    for key, value in pairs(tbl) do
        out[key] = value
    end

    local mt = getmetatable(tbl)
    if type(mt) == "table" then
        setmetatable(out, mt)
    end

    return out
end

local function deep_copy(source, seen)
    if type(source) ~= "table" then
        if type(source) == "userdata" or type(source) == "thread" then
            error("deepcopy: cannot copy a " .. type(source))
        end

        return source
    end

    if seen and seen[source] then
        return seen[source]
    end

    local copy = {}
    if seen then
        seen[source] = copy
    end

    for key, value in pairs(source) do
        copy[deep_copy(key, seen)] = deep_copy(value, seen)
    end

    local mt = getmetatable(source)
    if type(mt) == "table" then
        setmetatable(copy, mt)
    end

    return copy
end

-- Copies a value deeply. `noref` drops cycle tracking, so a self-referencing
-- table recurses forever; it exists for callers that know the input is a tree.
function M.deepcopy(tbl, noref)
    if noref then
        return deep_copy(tbl, nil)
    end

    return deep_copy(tbl, {})
end

local function deep_equal(a, b, visited)
    if a == b then
        return true
    end

    if type(a) ~= "table" or type(b) ~= "table" then
        return false
    end

    if visited[a] and visited[a][b] then
        return true
    end

    if not visited[a] then
        visited[a] = {}
    end
    visited[a][b] = true

    for key, value in pairs(a) do
        if b[key] == nil then
            return false
        end

        if not deep_equal(value, b[key], visited) then
            return false
        end
    end

    for key in pairs(b) do
        if a[key] == nil then
            return false
        end
    end

    return true
end

function M.deep_equal(a, b)
    return deep_equal(a, b, {})
end

local function key_less(a, b)
    local rank_a = SCALAR_RANK[type(a)]
    local rank_b = SCALAR_RANK[type(b)]

    if rank_a ~= rank_b then
        return rank_a < rank_b
    end

    if type(a) == "boolean" then
        return a == false and b == true
    end

    return a < b
end

-- Iterates a map in a deterministic key order: numbers first, then strings,
-- then booleans. A key of any other type is an error, because its order would
-- not be stable between runs.
function M.spairs(tbl)
    H.assert_table(tbl, "tbl")

    local keys = M.keys(tbl)
    for _, key in ipairs(keys) do
        if not SCALAR_RANK[type(key)] then
            error(string.format("spairs: cannot order a %s key", type(key)))
        end
    end

    table.sort(keys, key_less)

    local index = 0

    return function()
        index = index + 1

        local key = keys[index]
        if key == nil then
            return nil
        end

        return key, tbl[key]
    end
end

return M
