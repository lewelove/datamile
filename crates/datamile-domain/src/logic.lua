-- A Logic unit declares lock-rooted locators under `reads`. The first step of
-- each locator names a Media type, so the reads give both the unit's coverage
-- and the value each hook run receives.
local FILTER_EXPECTED = "true, false or nil"
local GROUPER_EXPECTED = "a string, a list of strings or nil"
local ORDER_EXPECTED = "strings, finite numbers, or nil"
local READS_ERROR =
    "%s: 'reads' must be a non-empty string or list of non-empty strings"
local GROUPS_ERROR =
    "grouper '%s': 'groups' must be a table of strings or a function"

local function read_parts(read)
    local dot = string.find(read, ".", 1, true)
    if dot == nil then
        return read, nil
    end
    return string.sub(read, 1, dot - 1), string.sub(read, dot + 1)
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
    local media, seen = {}, {}
    for _, read in ipairs(reads) do
        local declared = read_parts(read)
        if not seen[declared] then
            seen[declared] = true
            table.insert(media, declared)
        end
    end
    def.media = media

    return reads
end

-- A Grouper `groups` field is an ordered table or a function that receives
-- the observed group names. Any other type is a config error.
local function validate_groups(name, def)
    local groups = def.groups
    if groups == nil or type(groups) == "function" then
        return
    end
    if type(groups) ~= "table" or not datamile.tbl.islist(groups) then
        error(string.format(GROUPS_ERROR, name))
    end
    for _, entry in ipairs(groups) do
        if type(entry) ~= "string" then
            error(string.format(GROUPS_ERROR, name))
        end
    end
end

-- The old unit kinds still use a media list until their contract ticket.
local function unit_media(kind, name, def)
    def.media = __DATAMILE_SCOPE_MEDIA(kind .. " '" .. name .. "'", def.media)
    return def.media
end

-- `evaluate_config` always reads the manifest before any entity is evaluated,
-- so `unit_reads` and `unit_media` have already written every list.
local function applies(def, media_type)
    for _, declared in ipairs(def.media) do
        if declared == media_type then
            return true
        end
    end
    return false
end

-- Keeps every return value, including trailing nils, by recording the count.
local function pack(...)
    return { n = select("#", ...), ... }
end

-- Each run receives its own deep copy, so a hook cannot change the next run.
local function fresh_value(entity, steps)
    return datamile.tbl.deepcopy(datamile.get(entity, steps))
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

local function grouper_names(name, read, result)
    if result == nil then
        return {}
    end
    if type(result) == "string" then
        if result == "" then
            shape_error("grouper", name, read, "select", "an empty string",
                GROUPER_EXPECTED)
        end
        return { result }
    end
    if type(result) ~= "table" or not datamile.tbl.islist(result) then
        shape_error("grouper", name, read, "select", "a " .. type(result),
            GROUPER_EXPECTED)
    end

    local names = {}
    for _, item in ipairs(result) do
        if type(item) ~= "string" then
            shape_error("grouper", name, read, "select", "a " .. type(item),
                GROUPER_EXPECTED)
        end
        if item == "" then
            shape_error("grouper", name, read, "select", "an empty string",
                GROUPER_EXPECTED)
        end
        table.insert(names, item)
    end
    return names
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
        groupers = {},
        orders = {},
        libraries = {},
        shelves = {},
        cabinets = {},
        filters_order = REGISTRY.filters_order or {},
        groupers_order = REGISTRY.groupers_order or {},
        orders_order = REGISTRY.orders_order or {},
        libraries_order = REGISTRY.libraries_order or {},
        shelves_order = REGISTRY.shelves_order or {},
        cabinets_order = REGISTRY.cabinets_order or {}
    }
    for k, v in pairs(REGISTRY.filters or {}) do
        local reads = unit_reads("filter", k, v)
        manifest.filters[k] = {
            media = v.media,
            reads = reads,
            label = v.label
        }
    end
    for k, v in pairs(REGISTRY.groupers or {}) do
        local reads = unit_reads("grouper", k, v)
        validate_groups(k, v)
        manifest.groupers[k] = {
            media = v.media,
            reads = reads,
            label = v.label,
            groups = type(v.groups) == "table" and v.groups or {},
            index = v.index,
            count = v.count,
            reverse = v.reverse or false
        }
    end
    for k, v in pairs(REGISTRY.orders or {}) do
        local reads = unit_reads("order", k, v)
        manifest.orders[k] = {
            media = v.media,
            reads = reads,
            label = v.label,
            reverse = v.reverse or false
        }
    end
    for k, v in pairs(REGISTRY.libraries or {}) do
        manifest.libraries[k] = {
            media = unit_media("library", k, v),
            label = v.label or k,
            filters = v.filters or {},
            groupers = v.groupers or {},
            orders = v.orders or {}
        }
    end
    for k, v in pairs(REGISTRY.shelves or {}) do
        manifest.shelves[k] = {
            media = unit_media("shelf", k, v),
            label = v.label or k,
            reverse = v.reverse or false
        }
    end
    for k, v in pairs(REGISTRY.cabinets or {}) do
        manifest.cabinets[k] = {
            media = unit_media("cabinet", k, v),
            label = v.label or k,
            shelves = v.shelves or {},
            orders = v.orders or {}
        }
    end
    return manifest
end

-- Evaluates each Filter, Grouper, and Order once per Entity per covering read.
function __DATAMILE_EVALUATE_LOGIC(media_type, entity)
    local res = {
        filters = {},
        groupers = {},
        orders = {},
        libraries = {},
        shelves = {},
        shelf_sorts = {}
    }

    for k, v in pairs(REGISTRY.filters or {}) do
        if type(v.match) == "function" then
            for_each_covering_read(v, media_type, function(read, steps)
                local value = fresh_value(entity, steps)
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
    end

    for k, v in pairs(REGISTRY.groupers or {}) do
        if type(v.select) == "function" then
            local names, seen = {}, {}
            for_each_covering_read(v, media_type, function(read, steps)
                local value = fresh_value(entity, steps)
                local ok, sel_res = pcall(v.select, value)
                if not ok then
                    error(string.format(
                        "Error evaluating grouper '%s': %s", k, tostring(sel_res)))
                end
                for _, group in ipairs(grouper_names(k, read, sel_res)) do
                    if not seen[group] then
                        seen[group] = true
                        table.insert(names, group)
                    end
                end
            end)
            if #names > 0 then
                res.groupers[k] = names
            end
        end
    end

    for k, v in pairs(REGISTRY.orders or {}) do
        if type(v.sort) == "function" then
            for_each_covering_read(v, media_type, function(read, steps)
                local value = fresh_value(entity, steps)
                local results = pack(pcall(v.sort, value))
                res.orders[k] = order_slots(k, read, results)
            end)
        end
    end

    for k, v in pairs(REGISTRY.libraries or {}) do
        if applies(v, media_type) and type(v.match) == "function" then
            local ok, match_res = pcall(v.match, entity)
            if ok and match_res then
                res.libraries[k] = true
            elseif not ok then
                error(string.format("Error evaluating library '%s': %s", k, tostring(match_res)))
            end
        end
    end

    for k, v in pairs(REGISTRY.shelves or {}) do
        if applies(v, media_type) then
            if type(v.match) == "function" then
                local ok, match_res = pcall(v.match, entity)
                if ok and match_res then
                    res.shelves[k] = true
                elseif not ok then
                    error(string.format("Error evaluating shelf match '%s': %s", k, tostring(match_res)))
                end
            end
            if type(v.sort) == "function" then
                local ok, sort_res = pcall(v.sort, entity)
                if ok and sort_res ~= nil then
                    res.shelf_sorts[k] = sort_res
                elseif not ok then
                    error(string.format("Error evaluating shelf sort '%s': %s", k, tostring(sort_res)))
                end
            end
        end
    end

    return res
end

local function ordered_groups(name, observed, result)
    if type(result) ~= "table" or not datamile.tbl.islist(result) then
        error(string.format(
            "grouper '%s' groups: result must be a list of strings", name), 0)
    end

    local expected = {}
    for _, group in ipairs(observed) do
        expected[group] = true
    end

    local seen, ordered = {}, {}
    for _, group in ipairs(result) do
        if type(group) ~= "string" then
            error(string.format(
                "grouper '%s' groups: result contains a %s, expected strings",
                name, type(group)), 0)
        end
        if seen[group] then
            error(string.format(
                "grouper '%s' groups: duplicate group '%s'", name, group), 0)
        end
        if not expected[group] then
            error(string.format(
                "grouper '%s' groups: unknown group '%s'", name, group), 0)
        end
        seen[group] = true
        table.insert(ordered, group)
    end

    for _, group in ipairs(observed) do
        if not seen[group] then
            error(string.format(
                "grouper '%s' groups: missing group '%s'", name, group), 0)
        end
    end

    return ordered
end

-- Runs each Grouper `groups` hook once for a whole evaluation pass.
function __DATAMILE_ORDER_GROUPS(observed)
    local result = {}
    for k, v in pairs(REGISTRY.groupers or {}) do
        local names = observed[k] or {}
        local groups = v.groups
        local returned
        if groups == nil then
            returned = names
        elseif type(groups) == "function" then
            local argument = {}
            for _, group in ipairs(names) do
                table.insert(argument, group)
            end
            local ok, value = pcall(groups, argument)
            if not ok then
                error(string.format(
                    "grouper '%s' groups: %s", k, tostring(value)), 0)
            end
            returned = value
        else
            returned = groups
        end
        result[k] = ordered_groups(k, names, returned)
    end

    return result
end
