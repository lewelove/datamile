-- Checks and markers every `d.*` module shares.
--
-- The `empty_dict` marker lives here, not in `d.tbl`, so `d.tbl`, `d.fn` and
-- the serializers all read the same metatable.

local H = {}

-- Marks a table as an empty map, so a serializer writes `{}` and not `[]`.
H.empty_dict_mt = {
    __is_empty_dict = true,

    -- Writing a key turns the table into a normal one. A later list check then
    -- reads the real contents instead of the marker.
    __newindex = function(t, key, value)
        setmetatable(t, nil)
        rawset(t, key, value)
    end,
}

-- True when `v` carries the empty-map marker.
function H.is_empty_dict(v)
    if type(v) ~= "table" then
        return false
    end

    local mt = getmetatable(v)

    return type(mt) == "table" and mt.__is_empty_dict == true
end

-- True for a contiguous 1-based sequence: `{}` is a list, `{ [2] = "x" }` is
-- not, and an `empty_dict` is not either.
function H.islist(v)
    if type(v) ~= "table" or H.is_empty_dict(v) then
        return false
    end

    local count = 0

    for _ in pairs(v) do
        count = count + 1
    end

    for i = 1, count do
        if v[i] == nil then
            return false
        end
    end

    return true
end

-- True for a map: a table that is not a non-empty list. `{}` and an
-- `empty_dict` are maps, `{ 1 }` is not.
function H.is_dict(v)
    return type(v) == "table" and not (next(v) ~= nil and H.islist(v))
end

-- Fails loudly when `value` is not of the named Lua type.
function H.assert_type(value, name, expected)
    if type(value) ~= expected then
        error(string.format("%s: expected %s, got %s", name, expected, type(value)))
    end
end

-- Fails loudly on an option key outside `allowed`.
function H.assert_known_keys(tbl, allowed)
    for key in pairs(tbl) do
        if not allowed[key] then
            error(string.format("opts: unknown key %q", tostring(key)))
        end
    end
end

-- Fails loudly when `v` is not a table.
function H.assert_table(v, name)
    H.assert_type(v, name, "table")
end

-- Copies the empty-map marker from `src` to `dst`, so a transform of an empty
-- map stays an empty map.
function H.inherit_marker(src, dst)
    if H.is_empty_dict(src) then
        setmetatable(dst, H.empty_dict_mt)
    end

    return dst
end

-- True for a real number: rejects `NaN` and both infinities.
function H.is_finite(n)
    return type(n) == "number" and n == n and n ~= math.huge and n ~= -math.huge
end

return H
