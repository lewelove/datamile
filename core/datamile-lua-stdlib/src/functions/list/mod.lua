local H = ...

local M = {}

local function assert_list(value, name)
    H.assert_table(value, name)

    if not H.islist(value) then
        error(string.format("%s: expected a contiguous 1-based list", name))
    end
end

local function assert_integer(value, name)
    if type(value) ~= "number" or math.floor(value) ~= value then
        error(string.format("%s: expected an integer, got %s", name, tostring(value)))
    end
end

-- Resolves the `start`/`finish` pair against a list length. Both default to the
-- full range. Out-of-range or reversed bounds fail loudly instead of yielding a
-- silently short slice.
local function bounds(length, start, finish)
    local first = start or 1
    local last = finish or length

    assert_integer(first, "start")
    assert_integer(last, "finish")

    if length == 0 then
        if start ~= nil or finish ~= nil then
            error("start/finish: the list is empty")
        end

        return first, last
    end

    if first < 1 or first > length then
        error(string.format("start: expected a value in 1..%d, got %d", length, first))
    end

    if last < first or last > length then
        error(string.format("finish: expected a value in %d..%d, got %d", first, length, last))
    end

    return first, last
end

function M.extend(dst, src, start, finish)
    assert_list(dst, "dst")
    assert_list(src, "src")

    local first, last = bounds(#src, start, finish)

    for i = first, last do
        dst[#dst + 1] = src[i]
    end

    return dst
end

function M.slice(list, start, finish)
    assert_list(list, "list")

    local first, last = bounds(#list, start, finish)
    local out = {}

    for i = first, last do
        out[#out + 1] = list[i]
    end

    return out
end

function M.contains(list, value)
    assert_list(list, "list")

    for _, item in ipairs(list) do
        if item == value then
            return true
        end
    end

    return false
end

-- Keeps the items `fn(item, index)` accepts, in list order.
function M.filter(list, fn)
    assert_list(list, "list")

    if type(fn) ~= "function" then
        error(string.format("fn: expected function, got %s", type(fn)))
    end

    local out = {}

    for index, item in ipairs(list) do
        if fn(item, index) then
            out[#out + 1] = item
        end
    end

    return out
end

-- Replaces every item with `fn(item, index)`. A `nil` result is an error, so a
-- hole can never appear silently.
function M.map(list, fn)
    assert_list(list, "list")

    if type(fn) ~= "function" then
        error(string.format("fn: expected function, got %s", type(fn)))
    end

    local out = {}

    for index, item in ipairs(list) do
        local mapped = fn(item, index)
        if mapped == nil then
            error(string.format("fn: returned nil for index %d", index))
        end

        out[index] = mapped
    end

    return out
end

local function flatten_into(source, out)
    for _, item in ipairs(source) do
        if type(item) == "table" and H.islist(item) then
            flatten_into(item, out)
        else
            out[#out + 1] = item
        end
    end
end

-- Unrolls nested contiguous lists into one flat list. A table that is not a
-- list is a value and is kept as-is.
function M.flatten(list)
    assert_list(list, "list")

    local out = {}
    flatten_into(list, out)

    return out
end

local function identity(v)
    return v
end

local function field_getter(name)
    return function(v)
        if type(v) ~= "table" then
            return nil
        end

        return v[name]
    end
end

-- Returns a new list with the first item for every distinct key. `key` is a
-- function, or a field name of each item, and defaults to the item itself. An
-- item whose key is `nil` is always kept.
function M.unique(list, key)
    assert_list(list, "list")

    local getter = identity
    if type(key) == "function" then
        getter = key
    elseif type(key) == "string" then
        getter = field_getter(key)
    elseif key ~= nil then
        error(string.format("key: expected function, string or nil, got %s", type(key)))
    end

    local seen = {}
    local out = {}

    for _, item in ipairs(list) do
        local marker = getter(item)

        if marker == nil then
            out[#out + 1] = item
        elseif not seen[marker] then
            seen[marker] = true
            out[#out + 1] = item
        end
    end

    return out
end

-- Sums a list of numbers, or the results of `fn(item)` when given.
function M.sum(list, fn)
    assert_list(list, "list")

    if fn ~= nil and type(fn) ~= "function" then
        error(string.format("fn: expected function, got %s", type(fn)))
    end

    local total = 0

    for _, item in ipairs(list) do
        local value = item
        if fn then
            value = fn(item)
        end

        if type(value) ~= "number" then
            error(string.format("list: expected numbers, got %s", type(value)))
        end

        total = total + value
    end

    return total
end

return M
