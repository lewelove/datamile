_G.datamile = _G.datamile or _G.d or {}
_G.d = _G.datamile

_G.REGISTRY = {
    config = {},
    interfaces = {},
    actions = {},
    actions_order = {},
    filters = {},
    filters_order = {},
    facets = {},
    facets_order = {},
    orders = {},
    orders_order = {},
    presets = {}
}

function __DATAMILE_GET_CONFIG() return REGISTRY.config end
function __DATAMILE_GET_INTERFACES()
    local result = {}
    for name, intf in pairs(REGISTRY.interfaces or {}) do
        result[name] = {
            label = intf.label or name,
            description = intf.description
        }
    end
    return result
end

-- Every `d.<unit>(name, ...)` declaration shares one identifier rule. A name
-- is a lowercase identifier and never all digits: a dot path splits on "."
-- and a segment of digits reads as an array index, so an all-digit name would
-- never resolve.
local NAME_PATTERN = "^[a-z0-9_]+$"
local LETTER_PATTERN = "[a-z_]"

local function assert_name(kind, name)
    if type(name) ~= "string" or name == "" then
        error(string.format("%s: name must be a non-empty string", kind))
    end
    if not name:match(NAME_PATTERN) then
        error(string.format("%s '%s': name must match [a-z0-9_]+", kind, name))
    end
    if not name:match(LETTER_PATTERN) then
        error(string.format("%s '%s': name must not be all digits", kind, name))
    end
end

-- Fails when a name is invalid or already declared. Every registrar calls
-- this before it stores anything.
function __DATAMILE_DECLARE(kind, name, registry)
    assert_name(kind, name)
    if registry[name] ~= nil then
        error(string.format("%s '%s' is declared twice", kind, name))
    end
end

-- The one identifier check for a name outside a registrar, such as a Preset
-- role or name.
function __DATAMILE_ASSERT_NAME(kind, name)
    assert_name(kind, name)
end

-- The declared Action names in declaration order.
function __DATAMILE_GET_ACTIONS()
    local result = {}
    for _, name in ipairs(REGISTRY.actions_order or {}) do
        table.insert(result, name)
    end
    return result
end
