-- Reads a nested value from `root`.
--
-- Each argument is one key or one dot-separated path. A path segment that looks
-- like a whole number indexes the array part first, then falls back to the
-- string key.
--
-- Returns `nil` when the root is not a table, when no path is given, or when a
-- step is missing. `false`, `0` and `""` are real values and come back as-is.
return function(root, ...)
    if type(root) ~= "table" then
        return nil
    end

    local count = select("#", ...)
    if count == 0 then
        return nil
    end

    local current = root

    for i = 1, count do
        if type(current) ~= "table" then
            return nil
        end

        local step = select(i, ...)
        if step == nil then
            return nil
        end

        if type(step) == "string" and step:find(".", 1, true) then
            for part in step:gmatch("[^%.]+") do
                if type(current) ~= "table" then
                    return nil
                end

                local numeric = tonumber(part)
                if numeric and math.floor(numeric) == numeric and current[numeric] ~= nil then
                    current = current[numeric]
                else
                    current = current[part]
                end
            end
        else
            current = current[step]
        end
    end

    return current
end
