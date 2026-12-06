_G.datamile = _G.datamile or _G.d or {}
_G.d = _G.datamile

_G.REGISTRY = {
    config = {},
    interfaces = {},
    actions = {},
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
    cabinets_order = {}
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
local MEDIA_SCOPE_ERROR =
    "%s: 'media' must be a non-empty string or list of non-empty strings"

-- The one media-scope rule shared by actions and logic units: a string is one
-- type, a list is several, and both are normalized to a deduplicated list.
-- Empty names, empty lists and other types are declaration mistakes.
-- `allow_nil` is true only for an action, where nil means generic.
function __DATAMILE_SCOPE_MEDIA(owner, media, allow_nil)
    if media == nil then
        if allow_nil then
            return nil
        end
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

local function validate_action_text(name, field, value)
    if value == nil or type(value) == "function" then
        return
    end
    if type(value) ~= "string" or value == "" then
        error(string.format("action '%s': '%s' must be a non-empty string or function", name, field))
    end
end

function __DATAMILE_GET_ACTIONS()
    local result = {}
    for name, action in pairs(REGISTRY.actions or {}) do
        if type(action.run) ~= "function" then
            error(string.format("action '%s': 'run' must be a function", name))
        end
        validate_action_text(name, "label", action.label)
        validate_action_text(name, "description", action.description)
        result[name] = __DATAMILE_SCOPE_MEDIA(
            "action '" .. name .. "'", action.media, true) or {}
    end
    return result
end

-- Evaluates a static string or a `function(media)` presentation callback; a
-- callback must return text, otherwise the config is broken.
local function resolve_action_text(name, field, value, media)
    if value == nil then
        return nil
    end
    if type(value) == "string" then
        return value
    end

    local ok, result = pcall(value, media)
    if not ok or type(result) ~= "string" or result == "" then
        if media == nil then
            error(string.format("action '%s': '%s' callback failed", name, field))
        end
        error(string.format(
            "action '%s': '%s' callback failed for media '%s'",
            name, field, media))
    end
    return result
end

-- `label` and `description` are either static text or a callback per media
-- type; the canonical name stands in when no label is declared.
local function action_presentation(name, action, media)
    return {
        label = resolve_action_text(name, "label", action.label, media) or name,
        description = resolve_action_text(name, "description", action.description, media)
    }
end

function __DATAMILE_RESOLVE_ACTIONS(declarations)
    local result = {}
    for name, media_list in pairs(declarations) do
        local action = REGISTRY.actions[name]
        if action == nil then
            error(string.format("action '%s' is not declared", name))
        end
        -- A generic action keeps the flat pair; a scoped one nests one pair per
        -- media type under `media`.
        if #media_list == 0 then
            result[name] = action_presentation(name, action, nil)
        else
            local presentations = {}
            for _, media in ipairs(media_list) do
                presentations[media] = action_presentation(name, action, media)
            end
            result[name] = { label = name, media = presentations }
        end
    end
    return result
end
