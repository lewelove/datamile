-- Single-pass root compiler. Every hook runs in this VM; the finished tree
-- crosses into Rust exactly once, after all Lua tables are built.

-- Reserved node field carrying the opt-in sort key. `SORT_SIDECAR` in
-- compiler.rs reads the same name before JSON conversion strips it.
local SORT_FIELD = "__datamile_sort"

local MAP_TAGS = "tags"
local MAP_INFO = "info"
local MAP_OBJECTS = "objects"
local PARENT_FIELD = "parent"
local ROOT_RESERVED = { MAP_TAGS, MAP_INFO, MAP_OBJECTS }
local NODE_RESERVED = { MAP_TAGS, MAP_INFO, MAP_OBJECTS, PARENT_FIELD }

local function byte_less(left, right)
    local count = math.min(#left, #right)
    for index = 1, count do
        local left_byte = string.byte(left, index)
        local right_byte = string.byte(right, index)
        if left_byte ~= right_byte then
            return left_byte < right_byte
        end
    end
    return #left < #right
end

local function sorted_names(defs)
    local names = {}
    for name in pairs(defs or {}) do
        table.insert(names, name)
    end
    table.sort(names, byte_less)
    return names
end

local function copy_value(value, seen)
    if type(value) ~= "table" then
        return value
    end
    seen = seen or {}
    if seen[value] ~= nil then
        return seen[value]
    end
    local out = {}
    seen[value] = out
    for key, child in pairs(value) do
        out[copy_value(key, seen)] = copy_value(child, seen)
    end
    -- The array marker hides its metatable behind `__metatable = false`, so
    -- `getmetatable` returns false for an empty array. The copy gets the same
    -- shared marker table that the host uses for empty arrays.
    local meta = getmetatable(value)
    if meta == false and __DATAMILE_ARRAY_MT ~= nil then
        setmetatable(out, __DATAMILE_ARRAY_MT)
    elseif type(meta) == "table" then
        setmetatable(out, meta)
    end
    return out
end

local function read_copy(value)
    if type(value) == "table" then
        return copy_value(value)
    end
    return value
end

-- A context proxy keeps its values in a private backing table, so every read
-- and write passes through the reserved-name check.
local function make_context(owner, initial, reserved_names)
    local fields = {}
    for key, value in pairs(initial) do
        fields[key] = value
    end

    local reserved = {}
    for _, name in ipairs(reserved_names) do
        reserved[name] = true
    end

    local proxy = {}
    setmetatable(proxy, {
        __index = function(_, key)
            return fields[key]
        end,
        __newindex = function(_, key, value)
            if reserved[key] then
                error(string.format(
                    "%s: '%s' is reserved", owner, tostring(key)), 0)
            end
            fields[key] = value
        end
    })

    return proxy, fields
end

local function cycle_error(stack, field_id)
    local chain = {}
    local start = stack.active[field_id]
    for index = start, #stack.items do
        table.insert(chain, stack.items[index])
    end
    table.insert(chain, field_id)
    error("cyclic field dependency: " .. table.concat(chain, " -> "), 0)
end

local function call_field_hook(defs, name, ctx, stack, field_id)
    stack.active[field_id] = #stack.items + 1
    table.insert(stack.items, field_id)
    local ok, result = pcall(defs[name], ctx)
    table.remove(stack.items)
    stack.active[field_id] = nil
    if not ok then
        error(result, 0)
    end
    return result
end

-- One computed field map. A field resolves once, caches its value even when
-- nil, and returns a fresh copy for table values.
local function make_field_map(owner, ctx, map_name, defs, stack)
    defs = defs or {}
    local names = sorted_names(defs)
    local done = {}
    local cache = {}

    local function resolve(name)
        if type(name) ~= "string" or defs[name] == nil then
            error(string.format(
                "%s: undeclared %s.%s", owner, map_name, tostring(name)), 0)
        end
        if done[name] then
            return read_copy(cache[name])
        end

        local field_id = map_name .. "." .. name
        if stack.active[field_id] then
            cycle_error(stack, field_id)
        end

        local result = call_field_hook(defs, name, ctx, stack, field_id)
        if map_name == MAP_TAGS and result ~= nil then
            __DATAMILE_CHECK_TAG(owner, name, result)
        elseif map_name == MAP_INFO and result ~= nil then
            __DATAMILE_CHECK_INFO(owner, name, result)
        elseif map_name == MAP_OBJECTS and result ~= nil then
            result = __DATAMILE_CONVERT_OBJECT(owner, name, result)
        end
        done[name] = true
        cache[name] = result
        return read_copy(result)
    end

    local function force_all()
        for _, name in ipairs(names) do
            resolve(name)
        end
    end

    local proxy = {}
    setmetatable(proxy, {
        __index = function(_, key)
            return resolve(key)
        end,
        __newindex = function(_, key)
            error(string.format(
                "%s: cannot write %s.%s", owner, map_name, tostring(key)), 0)
        end,
        __pairs = function()
            force_all()
            local present = {}
            for _, name in ipairs(names) do
                if done[name] and cache[name] ~= nil then
                    table.insert(present, name)
                end
            end
            local index = 0
            local function next_value()
                index = index + 1
                local name = present[index]
                if name == nil then
                    return nil
                end
                return name, read_copy(cache[name])
            end
            return next_value, nil, nil
        end
    })

    return {
        proxy = proxy,
        force = force_all,
        materialize = function()
            local out = {}
            for _, name in ipairs(names) do
                local value = resolve(name)
                if value ~= nil then
                    out[name] = value
                end
            end
            return out
        end
    }
end

local function install_maps(owner, ctx, fields, def, stack)
    local tags = make_field_map(owner, ctx, MAP_TAGS, def.tags, stack)
    local info = make_field_map(owner, ctx, MAP_INFO, def.info_hooks, stack)
    local objects =
        make_field_map(owner, ctx, MAP_OBJECTS, def.objects, stack)
    fields[MAP_TAGS] = tags.proxy
    fields[MAP_INFO] = info.proxy
    fields[MAP_OBJECTS] = objects.proxy

    return { tags = tags, info = info, objects = objects }
end

local function eval_images(def, ctx)
    local out = {}
    for name, fn in pairs(def.images or {}) do
        local spec = fn(ctx)
        if spec ~= nil then
            out[name] = spec
        end
    end
    return out
end

local eval_node

-- `def.nodes` lists literal registered node names, in output order.
local function eval_child_nodes(def, ctx, root_dir)
    local out = {}

    for _, name in ipairs(def.nodes or {}) do
        local child = REGISTRY.media_nodes[name]
        if child == nil then
            error(string.format("unknown node '%s'", tostring(name)), 0)
        end

        local selected = child.select(ctx)
        local items = {}

        if type(selected) == "table" then
            for _, raw in ipairs(selected) do
                items[#items + 1] = eval_node(child, ctx, raw, root_dir, name)
            end
        elseif selected ~= nil then
            items[1] = eval_node(child, ctx, selected, root_dir, name)
        end

        if #items > 0 then
            out[name] = items
        end
    end

    return out
end

eval_node = function(def, parent_ctx, raw, root_dir, name)
    local owner = string.format("d.node '%s'", name)
    local initial = { [PARENT_FIELD] = parent_ctx }

    if type(raw) == "string" then
        local located = __DATAMILE_NODE_LOCATION(root_dir, raw, name)
        if located == nil then
            error(string.format("node select returned a missing path: %s", raw), 0)
        end
        initial.path = located.path
        initial.location = located.location
    elseif type(raw) == "table" then
        initial.path = parent_ctx.path
        initial.item = raw
    else
        error(string.format("node select returned %s, expected a path or a table", type(raw)), 0)
    end

    local ctx, fields = make_context(owner, initial, NODE_RESERVED)
    if type(def.ctx) == "function" then
        def.ctx(ctx)
    end

    local stack = { items = {}, active = {} }
    local maps = install_maps(owner, ctx, fields, def, stack)
    maps.tags.force()
    maps.info.force()
    maps.objects.force()

    local has_sort = type(def.sort) == "function"
    local sort_key
    if has_sort then
        sort_key = def.sort(ctx)
    end

    local result = {}
    if ctx.location ~= nil then
        result.location = ctx.location
    end
    result.tags = maps.tags.materialize()
    result.info = maps.info.materialize()
    result.objects = maps.objects.materialize()
    result.images = eval_images(def, ctx)
    result.nodes = eval_child_nodes(def, ctx, root_dir)

    if has_sort then
        result[SORT_FIELD] = { key = sort_key }
    end

    return result
end

function __DATAMILE_COMPILE_ROOT(media_type, root_dir)
    local def = REGISTRY.media_roots[media_type]
    if def == nil then
        error(string.format("d.media '%s' is not registered", tostring(media_type)), 0)
    end

    local owner = string.format("d.media '%s'", media_type)
    local ctx, fields = make_context(owner, {
        path = root_dir,
        location = __DATAMILE_DIR_LOCATION(root_dir)
    }, ROOT_RESERVED)

    if type(def.ctx) == "function" then
        def.ctx(ctx)
    end

    local stack = { items = {}, active = {} }
    local maps = install_maps(owner, ctx, fields, def, stack)
    maps.tags.force()
    maps.info.force()

    local id = def.id(ctx)
    if id == nil or id == "" then
        error("root id function returned an empty or nil value", 0)
    end
    ctx.id = tostring(id)

    maps.objects.force()
    local images = eval_images(def, ctx)
    local nodes = eval_child_nodes(def, ctx, root_dir)

    return {
        id = ctx.id,
        location = ctx.location,
        tags = maps.tags.materialize(),
        info = maps.info.materialize(),
        objects = maps.objects.materialize(),
        images = images,
        nodes = nodes
    }
end
