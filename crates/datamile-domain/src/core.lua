_G.datamile = _G.datamile or _G.d or {}
_G.d = _G.datamile

_G.REGISTRY = {
    config = {},
    interfaces = {},
    actions = {},
    actions_order = {},
    filters = {},
    filters_order = {},
    groupers = {},
    groupers_order = {},
    orders = {},
    orders_order = {},
    libraries = {},
    libraries_order = {},
    shelves = {},
    shelves_order = {},
    cabinets = {},
    cabinets_order = {},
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

local MEDIA_SCOPE_ERROR =
    "%s: 'media' must be a non-empty string or list of non-empty strings"

-- The one media-scope rule every logic unit shares: a string is one type, a
-- list is several, and both are normalized to a deduplicated list. Empty
-- names, empty lists and other types are declaration mistakes.
function __DATAMILE_SCOPE_MEDIA(owner, media)
    if media == nil then
        error(string.format(MEDIA_SCOPE_ERROR, owner))
    end
    if type(media) == "string" then
        if media == "" then
            error(string.format(MEDIA_SCOPE_ERROR, owner))
        end
        return { media }
    end
    if type(media) ~= "table" then
        error(string.format(MEDIA_SCOPE_ERROR, owner))
    end

    local list, seen = {}, {}
    for _, entry in ipairs(media) do
        if type(entry) ~= "string" or entry == "" then
            error(string.format(MEDIA_SCOPE_ERROR, owner))
        end
        if not seen[entry] then
            seen[entry] = true
            table.insert(list, entry)
        end
    end
    if #list == 0 then
        error(string.format(MEDIA_SCOPE_ERROR, owner))
    end
    return list
end

-- The client map, as a list in declaration order. A Lua map has no order, so
-- Rust reads the list and builds the ordered map itself.
function __DATAMILE_GET_ACTIONS()
    local result = {}
    for _, name in ipairs(REGISTRY.actions_order or {}) do
        local action = REGISTRY.actions[name]
        table.insert(result, {
            name = name,
            label = action.label,
            description = action.description
        })
    end
    return result
end
