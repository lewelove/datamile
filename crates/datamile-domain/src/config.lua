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
