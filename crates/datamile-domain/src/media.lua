_G.datamile = _G.datamile or {}
_G.d = _G.datamile

REGISTRY.media_roots = REGISTRY.media_roots or {}
REGISTRY.media_roots_order = REGISTRY.media_roots_order or {}
REGISTRY.media_nodes = REGISTRY.media_nodes or {}

-- The only methods a media entity has are tag/info/object/image. Everything
-- else (init, select, id, nodes) belongs in the body table.
local function show_method_name(name)
    if type(name) == "string" then
        return "'" .. name .. "'"
    end
    return tostring(name)
end

local function check_method_name(owner, method, name)
    if type(name) ~= "string" or name == "" then
        error(string.format(
            "%s: %s name %s must be a non-empty string",
            owner, method, show_method_name(name)))
    end
end

local function check_method_hook(owner, method, name, fn)
    if type(fn) ~= "function" then
        error(string.format(
            "%s: %s '%s' must be a function", owner, method, name))
    end
end

local function attach_methods(def, owner)
    def.tags = def.tags or {}
    def.info_hooks = def.info_hooks or {}
    def.objects = def.objects or {}
    def.images = def.images or {}

    def.tag = function(name, fn)
        check_method_name(owner, "tag", name)
        check_method_hook(owner, "tag", name, fn)
        def.tags[name] = fn
    end

    def.info = function(name, fn)
        check_method_name(owner, "info", name)
        __DATAMILE_CHECK_INFO_NAME(owner, name)
        check_method_hook(owner, "info", name, fn)
        def.info_hooks[name] = fn
    end

    def.object = function(name, fn)
        check_method_name(owner, "object", name)
        check_method_hook(owner, "object", name, fn)
        def.objects[name] = fn
    end

    def.image = function(name, fn)
        check_method_name(owner, "image", name)
        check_method_hook(owner, "image", name, fn)
        def.images[name] = fn
    end

    return def
end

local function register_root(name, def)
    __DATAMILE_DECLARE("d.media", name, REGISTRY.media_roots)
    if type(def) ~= "table" then
        error(string.format("d.media '%s': expected table, got %s", name, type(def)))
    end

    table.insert(REGISTRY.media_roots_order, name)
    REGISTRY.media_roots[name] = attach_methods(def, string.format("d.media '%s'", name))
    return REGISTRY.media_roots[name]
end

local function register_node(name, def)
    __DATAMILE_DECLARE("d.node", name, REGISTRY.media_nodes)
    if type(def) ~= "table" then
        error(string.format("d.node '%s': expected table, got %s", name, type(def)))
    end

    REGISTRY.media_nodes[name] = attach_methods(def, string.format("d.node '%s'", name))
    return REGISTRY.media_nodes[name]
end

_G.datamile.media = register_root
_G.datamile.node = register_node

-- `nodes` is a list of literal registered node names; there are no aliases.
local function node_defs(def, owner)
    local out = {}
    local seen = {}

    for _, name in ipairs(def.nodes or {}) do
        if type(name) ~= "string" or name == "" then
            error(owner .. ": nodes must list literal node names")
        end
        if seen[name] then
            error(string.format("%s: node '%s' is listed twice", owner, name))
        end
        seen[name] = true

        local child = REGISTRY.media_nodes[name]
        if child == nil then
            error(string.format("%s: unknown node '%s'", owner, name))
        end
        out[name] = child
    end

    return out
end

local function node_schema(def, owner, visiting)
    local nodes = {}

    for name, child in pairs(node_defs(def, owner)) do
        if visiting[name] then
            error(string.format("d.node cycle at '%s'", name))
        end
        visiting[name] = true

        -- The Lua type name lets Rust reject a non-function sort in Phase 0.
        local sort_kind = nil
        if child.sort ~= nil then
            sort_kind = type(child.sort)
        end
        nodes[name] = {
            has_select = type(child.select) == "function",
            sort_kind = sort_kind,
            nodes = node_schema(child, string.format("d.node '%s'", name), visiting),
        }
        visiting[name] = nil
    end

    return nodes
end

-- Data-only view of the schema: functions never cross into Rust.
function __DATAMILE_GET_MEDIA_MANIFEST()
    local roots = {}
    for name, def in pairs(REGISTRY.media_roots or {}) do
        roots[name] = {
            init = def.init,
            has_select = type(def.select) == "function",
            has_id = type(def.id) == "function",
            nodes = node_schema(def, string.format("d.media '%s'", name), {}),
        }
    end
    local declared_nodes = {}
    for name in pairs(REGISTRY.media_nodes or {}) do
        table.insert(declared_nodes, name)
    end
    table.sort(declared_nodes)

    return {
        roots_order = REGISTRY.media_roots_order or {},
        roots = roots,
        declared_nodes = declared_nodes
    }
end

-- Phase 1 discovery for one root type.
function __DATAMILE_MEDIA_SELECT(name, dir)
    local def = REGISTRY.media_roots[name]
    if not def then
        error(string.format("d.media '%s' is not registered", tostring(name)))
    end
    return def.select(dir)
end
