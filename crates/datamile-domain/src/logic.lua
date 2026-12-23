-- A Logic unit declares lock-rooted locators under `reads`. The first step of
-- each locator names a Media type, so the reads give both the unit's coverage
-- and the value each hook run receives.
local FILTER_EXPECTED = "true, false or nil"
local FACET_EXPECTED = "a string, a list of strings or nil"
local ORDER_EXPECTED = "strings, finite numbers, or nil"
local READS_ERROR =
    "%s: 'reads' must be a non-empty string or list of non-empty strings"
local FACET_VALUES_ERROR =
    "facet '%s': 'values' must be a table of strings or a function"

local UNIT_FIELDS = {
    filter = { reads = true, match = true },
    order = { reads = true, sort = true },
    facet = { reads = true, select = true, values = true },
}

local function read_parts(read)
    local dot = string.find(read, ".", 1, true)
    if dot == nil then
        return read, nil
    end
    return string.sub(read, 1, dot - 1), string.sub(read, dot + 1)
end

local function validate_unit_fields(kind, name, def)
    local owner = kind .. " '" .. name .. "'"
    if type(def) ~= "table" then
        error(string.format("%s: expected table, got %s", owner, type(def)))
    end

    local allowed = UNIT_FIELDS[kind]
    for field in pairs(def) do
        if not allowed[field] then
            error(string.format(
                "%s: unknown field '%s'", owner, tostring(field)))
        end
    end
end

local function validate_hook(kind, name, def, field)
    if type(def[field]) ~= "function" then
        error(string.format(
            "%s '%s': missing '%s' function", kind, name, field))
    end
end

local function unit_reads(kind, name, def)
    local owner = kind .. " '" .. name .. "'"
    local reads = def.reads
    if type(reads) == "string" then
        if reads == "" then
            error(string.format(READS_ERROR, owner))
        end
        reads = { reads }
    elseif type(reads) == "table" and datamile.tbl.islist(reads) then
        local list = {}
        for _, entry in ipairs(reads) do
            if type(entry) ~= "string" or entry == "" then
                error(string.format(READS_ERROR, owner))
            end
            table.insert(list, entry)
        end
        if #list == 0 then
            error(string.format(READS_ERROR, owner))
        end
        reads = list
    else
        error(string.format(READS_ERROR, owner))
    end

    def.reads = reads
    return reads
end

-- A Facet `values` field is an ordered string table, a function, or omitted.
local function validate_facet_values(name, def)
    local values = def.values
    if values == nil or type(values) == "function" then
        return
    end
    if type(values) ~= "table" or not datamile.tbl.islist(values) then
        error(string.format(FACET_VALUES_ERROR, name))
    end
    for _, entry in ipairs(values) do
        if type(entry) ~= "string" then
            error(string.format(FACET_VALUES_ERROR, name))
        end
    end
end

-- Keeps every return value, including trailing nils, by recording the count.
local function pack(...)
    return { n = select("#", ...), ... }
end

-- Calls the read chunk for `read`, so each hook run gets a fresh value.
local function fresh_value(read_fns, read)
    local load = read_fns[read]
    if load == nil then
        error(string.format("no read chunk for '%s'", read), 0)
    end
    return load()
end

-- Runs `fn(read, steps)` once for each read whose media type matches.
local function for_each_covering_read(def, media_type, fn)
    for _, read in ipairs(def.reads or {}) do
        local media, steps = read_parts(read)
        if media == media_type then
            fn(read, steps)
        end
    end
end

local function shape_error(kind, name, read, hook, got, expected)
    error(string.format(
        "%s '%s' locator '%s': %s returned %s, expected %s",
        kind, name, read, hook, got, expected), 0)
end

local function check_match(name, read, result)
    if result == nil or type(result) == "boolean" then
        return result == true
    end
    shape_error("filter", name, read, "match", "a " .. type(result),
        FILTER_EXPECTED)
end

local function facet_values_of(name, read, result)
    if result == nil then
        return {}
    end
    if type(result) == "string" then
        if result == "" then
            shape_error("facet", name, read, "select", "an empty string",
                FACET_EXPECTED)
        end
        return { result }
    end
    if type(result) ~= "table" or not datamile.tbl.islist(result) then
        shape_error("facet", name, read, "select", "a " .. type(result),
            FACET_EXPECTED)
    end

    local values = {}
    for _, item in ipairs(result) do
        if type(item) ~= "string" then
            shape_error("facet", name, read, "select", "a " .. type(item),
                FACET_EXPECTED)
        end
        if item == "" then
            shape_error("facet", name, read, "select", "an empty string",
                FACET_EXPECTED)
        end
        table.insert(values, item)
    end
    return values
end

local function order_slots(name, read, results)
    if not results[1] then
        error(string.format("Error evaluating order '%s': %s", name, tostring(results[2])))
    end

    local count = results.n - 1
    local packed = { n = count }
    for index = 1, count do
        local item = results[index + 1]
        local item_type = type(item)
        if item_type == "number" then
            if item ~= item or item == math.huge or item == -math.huge then
                shape_error("order", name, read, "sort", "a non-finite number",
                    ORDER_EXPECTED)
            end
        elseif item_type ~= "string" and item_type ~= "nil" then
            shape_error("order", name, read, "sort", "a " .. item_type,
                ORDER_EXPECTED)
        end
        packed[index] = item
    end

    return packed
end

function __DATAMILE_GET_LOGIC_MANIFEST()
    local manifest = {
        filters = {},
        facets = {},
        orders = {},
        filters_order = REGISTRY.filters_order or {},
        facets_order = REGISTRY.facets_order or {},
        orders_order = REGISTRY.orders_order or {}
    }
    for k, v in pairs(REGISTRY.filters or {}) do
        validate_unit_fields("filter", k, v)
        validate_hook("filter", k, v, "match")
        manifest.filters[k] = { reads = unit_reads("filter", k, v) }
    end
    for k, v in pairs(REGISTRY.facets or {}) do
        validate_unit_fields("facet", k, v)
        validate_hook("facet", k, v, "select")
        validate_facet_values(k, v)
        manifest.facets[k] = {
            reads = unit_reads("facet", k, v),
            values = type(v.values) == "table" and v.values or {}
        }
    end
    for k, v in pairs(REGISTRY.orders or {}) do
        validate_unit_fields("order", k, v)
        validate_hook("order", k, v, "sort")
        manifest.orders[k] = { reads = unit_reads("order", k, v) }
    end
    return manifest
end

-- Evaluates each Filter, Facet, and Order once per Entity per covering read.
function __DATAMILE_EVALUATE_LOGIC(media_type, read_fns)
    local res = {
        filters = {},
        facets = {},
        orders = {}
    }

    for k, v in pairs(REGISTRY.filters or {}) do
        for_each_covering_read(v, media_type, function(read, steps)
            local value = fresh_value(read_fns, read)
            local ok, match_res = pcall(v.match, value)
            if not ok then
                error(string.format(
                    "Error evaluating filter '%s': %s", k, tostring(match_res)))
            end
            if check_match(k, read, match_res) then
                res.filters[k] = true
            end
        end)
    end

    for k, v in pairs(REGISTRY.facets or {}) do
        local names, seen = {}, {}
        for_each_covering_read(v, media_type, function(read, steps)
            local value = fresh_value(read_fns, read)
            local ok, sel_res = pcall(v.select, value)
            if not ok then
                error(string.format(
                    "Error evaluating facet '%s': %s", k, tostring(sel_res)))
            end
            for _, facet_value in ipairs(facet_values_of(k, read, sel_res)) do
                if not seen[facet_value] then
                    seen[facet_value] = true
                    table.insert(names, facet_value)
                end
            end
        end)
        if #names > 0 then
            res.facets[k] = names
        end
    end

    for k, v in pairs(REGISTRY.orders or {}) do
        for_each_covering_read(v, media_type, function(read, steps)
            local value = fresh_value(read_fns, read)
            local results = pack(pcall(v.sort, value))
            res.orders[k] = order_slots(k, read, results)
        end)
    end

    return res
end

local function ordered_facet_values(name, observed, result)
    if type(result) ~= "table" or not datamile.tbl.islist(result) then
        error(string.format(
            "facet '%s' values: result must be a list of strings", name), 0)
    end

    local expected = {}
    for _, value in ipairs(observed) do
        expected[value] = true
    end

    local seen, ordered = {}, {}
    for _, value in ipairs(result) do
        if type(value) ~= "string" then
            error(string.format(
                "facet '%s' values: result contains a %s, expected strings",
                name, type(value)), 0)
        end
        if seen[value] then
            error(string.format(
                "facet '%s' values: duplicate value '%s'", name, value), 0)
        end
        if not expected[value] then
            error(string.format(
                "facet '%s' values: unknown value '%s'", name, value), 0)
        end
        seen[value] = true
        table.insert(ordered, value)
    end

    for _, value in ipairs(observed) do
        if not seen[value] then
            error(string.format(
                "facet '%s' values: missing value '%s'", name, value), 0)
        end
    end

    return ordered
end

-- Runs each Facet `values` hook once for a whole evaluation pass.
function __DATAMILE_ORDER_FACETS(observed)
    local result = {}
    for _, k in ipairs(REGISTRY.facets_order or {}) do
        local v = REGISTRY.facets[k]
        local values = observed[k] or {}
        local declaration = v.values
        local returned
        if declaration == nil then
            returned = values
        elseif type(declaration) == "function" then
            local argument = {}
            for _, value in ipairs(values) do
                table.insert(argument, value)
            end
            local ok, ordered = pcall(declaration, argument)
            if not ok then
                error(string.format(
                    "facet '%s' values: %s", k, tostring(ordered)), 0)
            end
            returned = ordered
        else
            returned = declaration
        end
        result[k] = ordered_facet_values(k, values, returned)
    end

    return result
end
