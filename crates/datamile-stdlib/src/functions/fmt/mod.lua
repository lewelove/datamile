local H = ...

local M = {}

local UNITS = { "B", "KB", "MB", "GB", "TB" }

-- Fails loudly for anything that is not a real, non-negative number. Negative
-- and non-finite input would otherwise format as nonsense such as `-1:59`.
local function assert_amount(value, name)
    if not H.is_finite(value) then
        error(string.format("%s: expected a finite number, got %s", name, tostring(value)))
    end

    if value < 0 then
        error(string.format("%s: expected a non-negative number, got %s", name, tostring(value)))
    end
end

-- Milliseconds as `M:SS`, or `H:MM:SS` once the hour is non-zero.
function M.duration(ms)
    assert_amount(ms, "ms")

    local total_seconds = math.floor(ms / 1000)
    local seconds = total_seconds % 60
    local minutes = math.floor(total_seconds / 60) % 60
    local hours = math.floor(total_seconds / 3600)

    if hours > 0 then
        return string.format("%d:%02d:%02d", hours, minutes, seconds)
    end

    return string.format("%d:%02d", minutes, seconds)
end

-- Byte count as a short human-readable string, e.g. `1.5 MB`.
function M.bytes(n)
    assert_amount(n, "n")

    local value = n
    local unit = 1

    while value >= 1024 and unit < #UNITS do
        value = value / 1024
        unit = unit + 1
    end

    if unit == 1 then
        return string.format("%d %s", math.floor(value + 0.5), UNITS[unit])
    end

    return string.format("%.1f %s", value, UNITS[unit])
end

return M
