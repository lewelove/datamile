# `d.action`

```lua
d.action(name, {
    label = "Open album",
    description = "Open a terminal in the album directory",
    run = function(ctx) ... end,
})
```

One named operation. A client calls it with `POST /api/x`, and the CLI calls it
with `datamile x`. Datamile ships no action of its own: every action is
declared by the configuration.

## The name

The name must match `[a-z0-9_]+` and must contain at least one letter or
underscore. An all-digit name is refused. A name outside this rule, such as
`Open-Terminal` or `open.terminal`, fails the load.

A name is unique. A second declaration with the same name fails the load.

`d.action` stores the name as written, and the daemon looks it up with the same
spelling. `datamile x` replaces `-` with `_` before lookup, so
`datamile x open-terminal` runs `open_terminal`.

## The body

| Field | Default | Meaning |
| --- | --- | --- |
| `run` | required | The function the action runs. |
| `label` | none | The text a client shows. |
| `description` | none | A second line a client can show. |

A body without a `run` function fails the load. A field outside the three names
fails the load, so a typo is not carried along unused.

`label` and `description` are optional static text. A function, an empty string,
or any other type fails the load.

## The run context

`run` receives one table.

| Field | Value |
| --- | --- |
| `targets` | Every target, in request order. Empty for a targetless run. |
| `options` | The trailing arguments, as a list of strings. |
| `isatty` | `true` when the caller has a terminal on standard input. |

`run` is called once per request, with every target in one context. A batch does
not call `run` once per target.

### One target

Each entry in `ctx.targets` is one table.

| Field | Value |
| --- | --- |
| `media` | The Media type of the entity. |
| `id` | The Entity id. |
| `steps` | The optional steps inside the Entity. It is `nil` when the request omitted it, and an empty list when the request sent `[]`. |
| `lock` | The whole Lock envelope table, `{ [media] = EntityLock }`. |
| `value` | `d.get(lock[media], steps)`. |

Every target in one Entity shares one `lock` table. An omitted `steps` and
`steps: []` give the whole Entity object as `value`. A non-empty `steps` gives
the value at that path, or `nil` when the path does not land.

```lua
d.action("open_terminal", {
    label = "Open Terminal",
    run = function(ctx)
        for _, target in ipairs(ctx.targets) do
            local dir = target.value.location.path
            d.system({ "alacritty" }, { cwd = dir, detach = true })
        end
    end,
})
```

An omitted `steps` or `steps: []` gives the EntityLock table as `value`. A
steps list `["nodes", "track", 1]` gives that node. A steps list
`["tags", "album"]` gives the tag value.

## The action map

A client reads the declared actions as one flat map, keyed by name and in
declaration order.

```json
{
  "open_folder": {
    "label": "Open folder",
    "description": "Open the entity folder"
  },
  "open_terminal": { "label": "Open Terminal" }
}
```

A field that the config leaves out is absent. A client shows its own fallback
text when `label` is absent.

## Validation

| Check | When |
| --- | --- |
| the name matches `[a-z0-9_]+` and is not all digits | declaration |
| the name is unique | declaration |
| `run` is a function | declaration |
| `label` and `description` are non-empty static strings | declaration |
| no other field is present | declaration |

A declaration error stops `init.lua`.

