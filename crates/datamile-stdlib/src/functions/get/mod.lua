-- Reads one nested value from `target`.
--
-- `path` is nil, a dot-separated string, or a list of keys and 1-based
-- indexes. A nil or empty path returns `target` itself.
--
-- The path is checked before `target` is read, so a typo fails loudly even
-- when `target` is nil. A valid path that does not resolve returns nil.
local H = ...

local function invalid(message)
    error("d.get: " .. message, 0)
end

-- A path index is a whole number from 1 to 2^53 - 1. Above that bound a Lua
-- number stops being exact, so the same string would read differently in Rust.
local MAX_INDEX = 2 ^ 53 - 1

local function is_index(value)
    return H.is_finite(value)
        and math.floor(value) == value
        and value >= 1
        and value <= MAX_INDEX
end

local function parse_string(path)
    if path == "" or path:sub(1, 1) == "." or path:sub(-1) == "." or path:find("..", 1, true) then
        invalid(string.format("invalid path syntax '%s'", path))
    end

    local steps = {}

    for segment in path:gmatch("[^%.]+") do
        if segment:match("^[0-9]+$") then
            if segment:sub(1, 1) == "0" then
                invalid(string.format(
                    "path index must be a positive integer (>= 1), got '%s'", segment))
            end

            local index = tonumber(segment)
            if not is_index(index) then
                invalid(string.format(
                    "path index must be a positive integer (>= 1), got '%s'", segment))
            end

            table.insert(steps, index)
        else
            table.insert(steps, segment)
        end
    end

    return steps
end

-- The steps of every path text this VM has read.
--
-- A hook reads the same handful of paths once per Entity, so the same text
-- arrives again and again and always parses the same way. Remembering the
-- steps turns a parse into a table lookup. The table is a module local, so it
-- lives in one VM and dies with it; nothing is shared between workers.
--
-- Only a text that parsed is stored, and the steps are only ever read, so a
-- remembered path cannot answer differently from a fresh parse.
local parsed = {}

local function steps_for(path)
    local remembered = parsed[path]
    if remembered then
        return remembered
    end

    local steps = parse_string(path)
    parsed[path] = steps

    return steps
end

local function parse_list(path)
    if not H.islist(path) then
        invalid("path must be a string, list, or nil")
    end

    local steps = {}

    for i, step in ipairs(path) do
        if type(step) == "string" and step ~= "" then
            steps[i] = step
        elseif is_index(step) then
            steps[i] = step
        else
            invalid(string.format(
                "path step %d must be a non-empty string or positive integer", i))
        end
    end

    return steps
end

return function(target, ...)
    if select("#", ...) > 1 then
        invalid("expected at most 2 arguments (target, path?)")
    end

    local path = ...

    local steps
    if path == nil then
        steps = {}
    elseif type(path) == "string" then
        steps = steps_for(path)
    elseif type(path) == "table" then
        steps = parse_list(path)
    else
        invalid("path must be a string, list, or nil")
    end

    if #steps == 0 then
        return target
    end

    local current = target

    for _, step in ipairs(steps) do
        if type(current) ~= "table" then
            return nil
        end

        current = current[step]
    end

    return current
end
