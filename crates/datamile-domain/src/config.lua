_G.datamile = _G.datamile or {}
_G.d = _G.datamile

local function validate_text(owner, field, value, expected)
    if value ~= nil and type(value) ~= "string" then
        error(string.format("%s: '%s' must be %s", owner, field, expected))
    end
end

_G.datamile.config = function(t)
    REGISTRY.config = t
end

_G.datamile.interface = function(name, t)
    __DATAMILE_DECLARE("d.interface", name, REGISTRY.interfaces)
    if type(t) ~= "table" then
        error(string.format("interface '%s': expected table, got %s", name, type(t)))
    end
    local run_fn = t.run
    if type(run_fn) ~= "function" then
        error(string.format("interface '%s': missing 'run' function", name))
    end
    local owner = string.format("interface '%s'", name)
    validate_text(owner, "label", t.label, "a string")
    validate_text(owner, "description", t.description, "a string")
    REGISTRY.interfaces[name] = {
        run = run_fn,
        label = t.label or name,
        description = t.description
    }
end

local ACTION_FIELDS = { run = true }

-- Fails when a field is not `run`.
local function validate_action(name, t)
    for field in pairs(t) do
        if not ACTION_FIELDS[field] then
            error(string.format(
                "action '%s': unknown field '%s'; use run",
                name, tostring(field)))
        end
    end
end

_G.datamile.action = function(name, t)
    __DATAMILE_DECLARE("d.action", name, REGISTRY.actions)
    if type(t) ~= "table" then
        error(string.format("action '%s': expected table, got %s", name, type(t)))
    end
    if type(t.run) ~= "function" then
        error(string.format("action '%s': missing 'run' function", name))
    end
    validate_action(name, t)

    table.insert(REGISTRY.actions_order, name)
    REGISTRY.actions[name] = { run = t.run }
end

_G.datamile.filter = function(name, t)
    __DATAMILE_DECLARE("d.filter", name, REGISTRY.filters)
    table.insert(REGISTRY.filters_order, name)
    REGISTRY.filters[name] = t
end

_G.datamile.facet = function(name, t)
    __DATAMILE_DECLARE("d.facet", name, REGISTRY.facets)
    table.insert(REGISTRY.facets_order, name)
    REGISTRY.facets[name] = t
end

_G.datamile.order = function(name, t)
    __DATAMILE_DECLARE("d.order", name, REGISTRY.orders)
    table.insert(REGISTRY.orders_order, name)
    REGISTRY.orders[name] = t
end

-- Reads one `[role, name]` identity and checks both names.
local function preset_identity(owner, value)
    if type(value) ~= "table" or not datamile.tbl.islist(value) or #value ~= 2 then
        error(string.format(
            "%s: identity must be a two-element list [role, name]", owner))
    end
    local role, name = value[1], value[2]
    __DATAMILE_ASSERT_NAME(owner .. " role", role)
    __DATAMILE_ASSERT_NAME(owner .. " name", name)
    return role, name
end

local PRESET_FIELDS = {
    label = true,
    description = true,
    action = true,
    predicate = true,
    sequence = true,
    split = true,
    presets = true,
}

_G.datamile.preset = function(identity, t)
    local role, name = preset_identity("d.preset", identity)
    local owner = string.format("d.preset ['%s', '%s']", role, name)
    if type(t) ~= "table" then
        error(string.format("%s: expected table, got %s", owner, type(t)))
    end
    for field in pairs(t) do
        if not PRESET_FIELDS[field] then
            error(string.format("%s: unknown field '%s'", owner, tostring(field)))
        end
    end
    validate_text(owner, "label", t.label, "a non-empty string")
    validate_text(owner, "description", t.description, "a non-empty string")
    validate_text(owner, "action", t.action, "a non-empty string")
    if t.presets ~= nil then
        if type(t.presets) ~= "table" or not datamile.tbl.islist(t.presets) then
            error(string.format(
                "%s: 'presets' must be a list of [role, name] pairs", owner))
        end
        for _, reference in ipairs(t.presets) do
            preset_identity(owner .. " 'presets' reference", reference)
        end
    end

    local role_registry = REGISTRY.presets[role]
    if role_registry == nil then
        role_registry = {}
        REGISTRY.presets[role] = role_registry
    end
    if role_registry[name] ~= nil then
        error(string.format("%s is declared twice", owner))
    end
    role_registry[name] = t
end
