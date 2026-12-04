local H = ...

local M = {}

local MONTH_LENGTHS = { 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31 }

local DATE_ONLY = "^(%d%d%d%d)%-(%d%d)%-(%d%d)$"
local DATE_AND_TIME = "^(%d%d%d%d%-%d%d%-%d%d)[Tt ](.+)$"
local SCHEME_AND_AUTHORITY = "^([A-Za-z][A-Za-z0-9+.-]*)://(.*)$"

-- nil, a whitespace-only string and an empty table all count as blank. `false`
-- and `0` do not: they are real values a config may mean.
local function is_blank(v)
    if v == nil then
        return true
    end

    if type(v) == "string" then
        return v:match("^%s*$") ~= nil
    end

    if type(v) == "table" then
        return next(v) == nil
    end

    return false
end

local function is_leap_year(year)
    return year % 4 == 0 and (year % 100 ~= 0 or year % 400 == 0)
end

local function days_in_month(year, month)
    if month == 2 and is_leap_year(year) then
        return 29
    end

    return MONTH_LENGTHS[month]
end

local function valid_date(year, month, day)
    local numeric_year = tonumber(year)
    local numeric_month = tonumber(month)
    local numeric_day = tonumber(day)

    if numeric_month < 1 or numeric_month > 12 then
        return false
    end

    return numeric_day >= 1 and numeric_day <= days_in_month(numeric_year, numeric_month)
end

-- True for `HH:MM:SS` with an optional fraction, and clock bounds checked.
local function valid_clock(clock)
    local hour, minute, second = clock:match("^(%d%d):(%d%d):(%d%d)$")
    if not hour then
        hour, minute, second = clock:match("^(%d%d):(%d%d):(%d%d)%.%d+$")
    end

    if not hour then
        return false
    end

    return tonumber(hour) <= 23 and tonumber(minute) <= 59 and tonumber(second) <= 60
end

-- Drops the trailing `Z` or `+HH:MM`/`-HH:MM` zone, or returns nil when there
-- is none.
local function without_zone(time_part)
    local zulu = time_part:match("^(.-)Z$")
    if zulu then
        return zulu
    end

    return time_part:match("^(.-)[+-]%d%d:%d%d$")
end

-- Accepts `YYYY-MM-DD`, or a full RFC 3339 timestamp with `T`, `t` or a space
-- between date and time, an optional fraction and a required zone.
--
-- The bounds are checked here, not by the patterns: `2023-02-30` and `24:00:00`
-- must fail even though they match the shape. Lua patterns cannot make a group
-- optional, so the date, the zone and the clock are parsed in separate steps.
local function is_datetime(s)
    local year, month, day = s:match(DATE_ONLY)
    if year then
        return valid_date(year, month, day)
    end

    local date_part, time_part = s:match(DATE_AND_TIME)
    if not date_part then
        return false
    end

    year, month, day = date_part:match(DATE_ONLY)
    if not valid_date(year, month, day) then
        return false
    end

    local clock = without_zone(time_part)
    if not clock then
        return false
    end

    return valid_clock(clock)
end

-- Accepts an RFC 3986 URI with a scheme and a non-empty authority. The one
-- empty-authority form is `file:///path`.
local function is_url(s)
    if s:find("[%s%c]") then
        return false
    end

    local scheme, rest = s:match(SCHEME_AND_AUTHORITY)
    if not scheme then
        return false
    end

    local authority = rest:match("^([^/?#]*)")
    if authority ~= "" then
        return true
    end

    return scheme == "file" and rest:sub(1, 1) == "/"
end

local function is_path(s)
    return #s > 0 and not s:find("\0", 1, true)
end

local VALIDATORS = {
    string = function(v)
        return type(v) == "string"
    end,
    number = H.is_finite,
    float = H.is_finite,
    integer = function(v)
        return H.is_finite(v) and math.floor(v) == v
    end,
    boolean = function(v)
        return type(v) == "boolean"
    end,
    table = function(v)
        return type(v) == "table"
    end,
    list = H.islist,
    array = H.islist,
    dict = H.is_dict,
    object = H.is_dict,
    datetime = function(v)
        return type(v) == "string" and is_datetime(v)
    end,
    path = function(v)
        return type(v) == "string" and is_path(v)
    end,
    url = function(v)
        return type(v) == "string" and is_url(v)
    end,
}

function M.present(v, msg)
    if is_blank(v) then
        error(msg or "Value must be present and non-empty")
    end

    return v
end

-- Returns the first argument that is not blank, or `nil` when all are.
function M.coalesce(...)
    local count = select("#", ...)

    for i = 1, count do
        local v = select(i, ...)
        if not is_blank(v) then
            return v
        end
    end

    return nil
end

-- Validates `v` against `kind` and returns it. `nil` and `""` mean "not set"
-- and pass through as `nil`. The kind is checked first, so a typo fails loudly
-- even when the value is blank.
function M.check(v, kind)
    local validator = VALIDATORS[kind]
    if not validator then
        error(string.format("check: unknown kind %q", tostring(kind)))
    end

    if v == nil or v == "" then
        return nil
    end

    if not validator(v) then
        error(string.format("check: expected %s, got %s %s", kind, type(v), tostring(v)))
    end

    return v
end

return M
