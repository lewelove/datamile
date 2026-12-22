_G.datamile = _G.datamile or {}
_G.d = _G.datamile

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
    REGISTRY.interfaces[name] = {
        run = run_fn,
        label = t.label or name,
        description = t.description
    }
end

local ACTION_FIELDS = { label = true, description = true, run = true }

-- Fails when a field is not one of `label`, `description` or `run`, or when
-- `label`/`description` is not static text.
local function validate_action(name, t)
    for field in pairs(t) do
        if not ACTION_FIELDS[field] then
            error(string.format(
                "action '%s': unknown field '%s'; use label, description, or run",
                name, tostring(field)))
        end
    end

    for _, field in ipairs({ "label", "description" }) do
        local value = t[field]
        if value ~= nil and (type(value) ~= "string" or value == "") then
            error(string.format(
                "action '%s': '%s' must be a non-empty string", name, field))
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
    REGISTRY.actions[name] = {
        label = t.label,
        description = t.description,
        run = t.run
    }
end

_G.datamile.filter = function(name, t)
    __DATAMILE_DECLARE("d.filter", name, REGISTRY.filters)
    table.insert(REGISTRY.filters_order, name)
    REGISTRY.filters[name] = t
end

_G.datamile.grouper = function(name, t)
    __DATAMILE_DECLARE("d.grouper", name, REGISTRY.groupers)
    table.insert(REGISTRY.groupers_order, name)
    REGISTRY.groupers[name] = t
end

_G.datamile.order = function(name, t)
    __DATAMILE_DECLARE("d.order", name, REGISTRY.orders)
    table.insert(REGISTRY.orders_order, name)
    REGISTRY.orders[name] = t
end

_G.datamile.library = function(name, t)
    __DATAMILE_DECLARE("d.library", name, REGISTRY.libraries)
    table.insert(REGISTRY.libraries_order, name)
    REGISTRY.libraries[name] = t
end

_G.datamile.shelf = function(name, t)
    __DATAMILE_DECLARE("d.shelf", name, REGISTRY.shelves)
    table.insert(REGISTRY.shelves_order, name)
    REGISTRY.shelves[name] = t
end

_G.datamile.cabinet = function(name, t)
    __DATAMILE_DECLARE("d.cabinet", name, REGISTRY.cabinets)
    table.insert(REGISTRY.cabinets_order, name)
    REGISTRY.cabinets[name] = t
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

-- Fails when an option list is not a list of non-empty strings.
local function preset_name_list(owner, field, value)
    if value == nil then
        return
    end
    if type(value) ~= "table" or not datamile.tbl.islist(value) then
        error(string.format("%s: '%s' must be a list of strings", owner, field))
    end
    for _, entry in ipairs(value) do
        if type(entry) ~= "string" or entry == "" then
            error(string.format(
                "%s: '%s' must be a list of non-empty strings", owner, field))
        end
    end
end

_G.datamile.preset = function(identity, t)
    local role, name = preset_identity("d.preset", identity)
    local owner = string.format("d.preset ['%s', '%s']", role, name)
    if type(t) ~= "table" then
        error(string.format("%s: expected table, got %s", owner, type(t)))
    end
    preset_name_list(owner, "filters", t.filters)
    preset_name_list(owner, "orders", t.orders)
    preset_name_list(owner, "groupers", t.groupers)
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
