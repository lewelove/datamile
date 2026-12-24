local H = ...

local M = {}

-- The only keys `gsplit`/`split` accept in their `opts` table.
local SPLIT_OPTS = { plain = true, trimempty = true }

-- Reads `opts` for `gsplit`/`split`. Any key other than `plain` and
-- `trimempty` is an error, so a typo cannot silently fall back to pattern
-- matching.
local function split_options(opts)
    local options = { plain = false, trimempty = false }

    if opts == nil then
        return options
    end

    H.assert_table(opts, "opts")

    for key in pairs(opts) do
        if not SPLIT_OPTS[key] then
            error(string.format("opts: unknown key %q", tostring(key)))
        end
    end

    for key in pairs(SPLIT_OPTS) do
        if opts[key] ~= nil then
            H.assert_type(opts[key], "opts." .. key, "boolean")
            options[key] = opts[key]
        end
    end

    return options
end

-- Walks `s` and yields one segment per call. An empty `sep` yields single
-- bytes. `options.trimempty` drops empty segments instead of yielding them.
local function split_iterator(s, sep, options)
    local start = 1
    local done = false

    return function()
        while not done do
            local segment
            local next_start

            if sep == "" then
                if start > #s then
                    done = true
                    break
                end

                segment = s:sub(start, start)
                next_start = start + 1
            else
                local first, last = s:find(sep, start, options.plain)
                if first then
                    segment = s:sub(start, first - 1)
                    next_start = last + 1
                else
                    segment = s:sub(start)
                    next_start = #s + 1
                    done = true
                end
            end

            start = next_start

            if not options.trimempty or segment ~= "" then
                return segment
            end
        end

        return nil
    end
end

function M.startswith(s, prefix)
    H.assert_type(s, "s", "string")
    H.assert_type(prefix, "prefix", "string")

    return s:sub(1, #prefix) == prefix
end

function M.endswith(s, suffix)
    H.assert_type(s, "s", "string")
    H.assert_type(suffix, "suffix", "string")

    return suffix == "" or s:sub(-#suffix) == suffix
end

-- Strips leading and trailing whitespace, including newlines, and keeps inner
-- runs untouched.
function M.trim(s)
    H.assert_type(s, "s", "string")

    local first = s:find("%S")
    if not first then
        return ""
    end

    local last = #s
    while last > first and s:sub(last, last):match("%s") do
        last = last - 1
    end

    return s:sub(first, last)
end

-- Escapes every Lua pattern special character with `%`.
function M.pesc(s)
    H.assert_type(s, "s", "string")

    return (s:gsub("[%^%$%(%)%%%.%[%]%*%+%-%?]", "%%%1"))
end

-- Percent-encodes every byte outside the RFC 3986 unreserved set
-- (A-Z, a-z, 0-9, "-", ".", "_", "~"). It works byte by byte, so multi-byte
-- UTF-8 becomes one escape per byte: "‽" -> "%E2%80%BD".
function M.uri_encode(s)
    H.assert_type(s, "s", "string")

    return (s:gsub("[^%w%-%._~]", function(c)
        return string.format("%%%02X", c:byte())
    end))
end

function M.gsplit(s, sep, opts)
    H.assert_type(s, "s", "string")
    H.assert_type(sep, "sep", "string")

    return split_iterator(s, sep, split_options(opts))
end

function M.split(s, sep, opts)
    local parts = {}

    for segment in M.gsplit(s, sep, opts) do
        parts[#parts + 1] = segment
    end

    return parts
end

function M.word_count(s)
    H.assert_type(s, "s", "string")

    local count = 0

    for _ in s:gmatch("%S+") do
        count = count + 1
    end

    return count
end

-- Leading integer prefix, or nil when the string starts with anything else.
-- `"03 - Title.flac"` -> 3, `"disc2"` -> nil, `"3/12"` -> 3.
function M.leading_int(s)
    H.assert_type(s, "s", "string")

    local digits = s:match("^%s*(%d+)")
    if not digits then
        return nil
    end

    return tonumber(digits)
end

return M
