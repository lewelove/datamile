# Actions

An Action is a configured side-effecting command over an ordered list of Targets. The resolver maps request targets against the in-memory Entity index, then `run(ctx)` is called once with every Target in `ctx.targets`. Actions are the only way a configuration performs side effects such as playback changes.

## Declaration

```lua
datamile.action(name, {
  label = "Play",                 -- optional, non-empty string
  description = "Play targets",   -- optional, non-empty string
  run = function(ctx) ... end,    -- required function
})
```

- `name` is a unique identifier matching `[a-z0-9_]+` with at least one non-digit. It is matched exactly as written.
- The definition accepts only `label`, `description`, and `run`. Any unknown field fails the configuration load.
- `label` and `description` are static non-empty strings. When present they appear on the wire; when omitted the key is absent.
- `run` is required and must be a function.

`INIT` and `LOGIC_UPDATE` carry a top-level flat `actions` map:

```json
{
  "actions": {
    "play": { "label": "Play", "description": "Play the targets" },
    "queue": { "label": "Queue" }
  }
}
```

`LOGIC_UPDATE` replaces the map. A client uses it to know which actions exist and what labels they carry.

## Target

```json
{ "media": "album", "id": "SAW 85-92", "steps": ["nodes", "track", 1] }
```

- `media` is required, non-empty, and a declared Media type.
- `id` is required, non-empty, and a non-null string.
- `steps` is optional. Present `steps` is a `Steps` list from `locator.md`, inside the Entity, and may be empty. Omitted is valid. `null` is invalid.
- Only `media`, `id`, and `steps` are allowed. Unknown keys are errors.

`steps` value modes:

| `steps` | `value` |
| --- | --- |
| omitted | the whole entity object `lock[media]` |
| `[]` | the whole entity object `lock[media]` |
| non-empty list | the value at that path inside `lock[media]`, or `nil` when it does not land |

`lock` is always the full Lock envelope `{ [media] = entity }` for every mode. `value` is always `d.get(lock[media], steps)`.

## One run, every target

The resolver maps every request target to one context target and calls `run(ctx)` once.

- Request order is preserved.
- Duplicate targets keep their positions.
- An empty target list gives an empty `ctx.targets`, and the action still runs.
- A raised error from `run` fails the whole request. A partially applied side effect is never reported as success.
- Each distinct `(media, id)` is resolved once per request. Every target entry for that Entity shares one full-Lock table.
- A full-Lock table is fresh per request. One request cannot see a mutation made by another request.

## Context

```
ctx = {
  targets = { { media, id, steps, lock, value }, ... },
  options = { "..." },
  isatty  = true | false,
}
```

- `media` is the Media type of the target.
- `id` is the Entity id.
- `steps` is the `steps` list from the request inside the Entity. It is `nil` when the request omitted `steps` and `[]` when the request sent `[]`.
- `lock` is the full Lock envelope shared by all targets of the same Entity in this request.
- `value` is `d.get(lock[media], steps)`, a reference into the shared `lock` table, not a copy. Omitted steps and `steps: []` give `lock[media]`. A non-empty path gives the value at that path or `nil`.
- `options` is the list of option strings from the request.
- `isatty` says whether standard input is a terminal.

## Resolution

Resolution runs against the in-memory Entity index, never disk.

1. Check the request shape: unknown keys, missing or non-string `media` or `id`, non-string or `null` `steps`, and malformed `steps` entries are request errors.
2. Check `media` is a declared Media type.
3. `id` must be non-empty.
4. A `steps` list is valid when each step is a non-empty key or a 1-based index at most `2^53 - 1`. An empty list is valid. Steps are not checked against a data schema.
5. If the Entity id is not in the index, the whole request fails with `404`.
6. A well-formed `steps` path that does not land gives `value = nil`. It does not filter or drop the target.
7. Each request target produces one context target in order. Duplicate targets each produce an entry.
8. When the request executes, the full-Lock bytecode chunk is loaded and called once per distinct `(media, id)`. Every target of that Entity shares the resulting table. See `logic-runtime.md`.

Action names are exact. A near-miss name fails as unknown instead of matching another action.

## `POST /api/x`

```
{ "name": "play", "targets": [ ... ], "options": [ ... ], "execute": true }
```

- `name` is required.
- `targets` defaults to `[]`. It is a list of targets as above.
- `options` is a list of strings or `null` and defaults to `[]`.
- `execute` is a boolean and defaults to `true`.
- Unknown fields are rejected.

Responses:

- Unknown action: `404`.
- `execute: true`: resolve, run `run(ctx)` once with every target, then answer `{ "status": "ok" }`. An action error is `500` with its message.
- `execute: false`: resolve and return `ActionTargets` without running Lua:

```json
{
  "locks": [
    { "album": { "id": "SAW 85-92" } }
  ],
  "targets": [
    {
      "media": "album",
      "id": "SAW 85-92",
      "steps": ["nodes", "track", 1],
      "lock_index": 1
    },
    {
      "media": "album",
      "id": "SAW 85-92",
      "lock_index": 1
    }
  ]
}
```

- `locks` has one full Lock envelope per distinct `(media, id)`, in first-reference order.
- `targets` has one entry per request target, in request order with duplicates preserved.
- `lock_index` is the 1-based index of the target's Lock in `locks`. Duplicate targets share the same `lock_index`.
- The response carries `steps` when the request sent `steps`, including `[]`; it omits `steps` when the request omitted it.

An empty target list resolves to an empty target list and still lets the action run.

## CLI caller

```
datamile x NAME [-t LOCATOR ID]... [-l FILE [LOCATOR]]... [-- OPTION...]
```

- `NAME` comes first, so `-l`'s optional value is unambiguous.
- `-t LOCATOR ID` names a target. The locator is lock-rooted; `expand_locator` gives `media` and `steps`. `-t album <id>` omits `steps`; `-t album.tags.genre <id>` gives that path.
- `-l FILE [LOCATOR]` reads a Lock file. The Media type comes from the envelope and the id from the Lock. Without a locator it omits `steps`; with a locator it gives that path. A locator whose Media type differs from the envelope fails in the CLI before the request.
- With neither flag, one `*.lock.json` in the working directory becomes the target. None means an empty target list. Several are ambiguous and fail.
- Repeated `-t` and `-l` keep their written order and duplicates.
- The CLI sends `execute: false`, receives the resolved Locks and target coordinates, and runs the action once in its own process. The action keeps the caller's terminal and working directory. A failure exits non-zero.
- The CLI builds each context target as `lock = locks[lock_index - 1]`, `value = d.get(lock[media], steps)`, and passes through `media`, `id`, and `steps`.

## Cost

- One request target costs one entry in `ctx.targets`.
- Each distinct `(media, id)` costs one full-Lock chunk load and one Lua table. All duplicate targets for that Entity share the table.
- `execute: false` loads no bytecode and runs no Lua.
- A View produces rows in sequence order; a client sends those rows as action targets to preserve sequence. The action receives the target order the caller wrote.

## Boundaries

- One run per request with every target. Per-target runs and batched streaming are not part of this model.
- No target deduplication. Duplicates are kept in place because queue actions may enqueue the same media twice.
- No wildcard steps. A step path names one exact chain; to select a whole list, name the list.
- Steps are syntax-checked only, never against a Lock schema.
- No predicate-to-sequence expansion in `/api/x`; a View produces the ordered target list first.
- `targets` entries name one Entity and optional steps inside it. A target always needs `media` and `id`.
- `d.x` invocation from Lua is not provided.
- Actions, their names, and their side effects belong to configuration. The server has no fixed playback policy routes; playback actions are declared configuration that calls `d.mpd` (see `playback.md`).
