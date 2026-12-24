# Actions

Owns: Action declaration, targets, context, resolution, /api/x, and the CLI caller.
Code homes: crates/datamile-domain, crates/datamile-server, crates/datamile

An Action is a configured side-effecting command over an ordered list of Targets. The resolver maps request targets against the in-memory Entity index, then `run(ctx)` is called once with every Target in `ctx.targets`. Actions are the only way a configuration performs side effects such as playback changes.

## Declaration

```lua
datamile.action(name, {
  run = function(ctx) ... end,    -- required function
})
```

- `name` is a unique identifier matching `[a-z0-9_]+` with at least one non-digit. Lookup is exact. The CLI normalizes every `-` in the requested name to `_` before the request; the server does no normalization.
- The definition accepts only `run`. Any unknown field fails the configuration load.
- `run` is required and must be a function.

`GET /api/init` and the socket `INIT` frame carry a top-level `actions` array of
declared names in natural name order:

```json
{
  "actions": ["play", "queue"]
}
```

An Action carries a name and a `run` function. Presets carry Action labels, descriptions, and offerings (`config/presets.md`). `CONFIG_UPDATE` tells a client to call
`GET /api/init` for the current snapshot.

## Target

```json
{ "media": "album", "id": "SAW 85-92", "steps": ["nodes", "track", 1] }
```

- `media` is required, non-empty, and a declared Media type.
- `id` is required, non-empty, and a non-null string.
- `steps` is optional. Present `steps` is a `Steps` list from `model/locator.md`, inside the Entity, and may be empty. Omitted is valid. `steps: null` fails validation.
- Unknown keys are errors.

`steps` value modes:

| `steps` | `value` |
| --- | --- |
| omitted | the whole entity object `lock[media]` |
| `[]` | the whole entity object `lock[media]` |
| non-empty list | the value at that path inside `lock[media]`, or `nil` for an absent path |

`lock` is always the full Lock envelope `{ [media] = entity }` for every mode. `value` is always `d.get(lock[media], steps)`.

## One run, every target

The resolver maps every request target to one context target and calls `run(ctx)` once.

- Request order is preserved.
- Duplicate targets keep their positions.
- An empty target list gives an empty `ctx.targets`, and the action still runs.
- A raised error from `run` fails the whole request and reports failure.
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
- `value` is `d.get(lock[media], steps)`, a reference into the shared `lock` table. Omitted steps and `steps: []` give `lock[media]`. A non-empty path gives the value at that path or `nil`.
- `options` is the list of option strings from the request.
- `isatty` says whether standard input is a terminal.

## Resolution

Resolution runs against the in-memory Entity index.

1. Check the request shape: unknown keys, missing or non-string `media` or `id`, non-string or `null` `steps`, and malformed `steps` entries are request errors.
2. Check `media` is a declared Media type.
3. `id` must be non-empty.
4. Steps are syntax-checked: each step is a non-empty key or a 1-based index at most `2^53 - 1`. An empty list is valid. Data schema belongs to the Lock.
5. An unknown Entity id fails the whole request with `404`.
6. A well-formed `steps` path that lands nowhere gives `value = nil`. The target stays in the request.
7. Each request target produces one context target in order. Duplicate targets each produce an entry.
8. When the request executes, the full-Lock bytecode chunk is loaded and called once per distinct `(media, id)`. Every target of that Entity shares the resulting table. See `engine/runtime.md`.

Action names are exact in the request. A near-miss name fails as unknown instead of matching another action. The CLI accepts the hyphen spelling and normalizes it to `_` before sending; see "CLI caller".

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

- Unknown action: `404` with `{"error": "Action '<name>' is not registered."}`.
- `execute: true`: resolve, run `run(ctx)` once with every target, then answer `{ "status": "ok" }`. An action error is `500` with `{"error": "<message>"}`.
- Request JSON errors: a missing or non-JSON content type is 415, a type or missing-field error is 400, and malformed JSON syntax is 422. Every error body is `{"error": "<message>"}`.
- Target errors: an invalid target or an undeclared Media type is 400 naming the field or Media type; an unindexed Entity is 404; a corrupt stored Lock or a failed resolution task is 500.
- `execute: false`: resolve and return `ActionTargets` before Lua execution:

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
- `-l FILE [LOCATOR]` reads a Lock file. The Media type comes from the envelope and the id from the Lock. Without a locator it omits `steps`. A locator whose steps are empty omits `steps`; a locator with steps gives that path. A locator whose Media type differs from the envelope fails in the CLI before the request.
- With neither flag, one `*.lock.json` in the working directory becomes the target. None means an empty target list. Several are ambiguous and fail.
- Repeated `-t` and `-l` keep their written order and duplicates.
- The CLI sends `execute: false`, receives the resolved Locks and target coordinates, and runs the action once in its own process. The action keeps the caller's terminal and working directory. A failure exits non-zero.
- The CLI requires a running daemon and checks its identity before the request; see `clients/cli.md`.
- The CLI builds each context target as `lock = locks[lock_index - 1]`, `value = d.get(lock[media], steps)`, and passes through `media`, `id`, and `steps`.

## Cost

- One request target costs one entry in `ctx.targets`.
- Each distinct `(media, id)` costs one full-Lock chunk load and one Lua table. All duplicate targets for that Entity share the table.
- `execute: false` resolves stored Lock data before Lua execution.
- A View produces rows in sequence order; a client sends those rows as action targets to preserve sequence. The action receives the target order the caller wrote.

## Boundaries

- One run per request covers the full ordered target list.
- Target duplicates stay in request order because queue actions may enqueue the same media twice.
- A step path names one exact chain. To select a whole list, name the list.
- Steps are syntax-checked only.
- A View produces the ordered target list first. The client sends that list to `/api/x`.
- `targets` entries name one Entity and optional steps inside it. A target needs `media` and `id`.
- Actions, their names, and their side effects belong to configuration. Playback actions are declared configuration that calls `d.mpd` (see `playback/playback.md`).
