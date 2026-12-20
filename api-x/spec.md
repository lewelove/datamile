# The action contract: one run, every target, in the order given

## Problem Statement

Today an action target is a `TargetKey`: one Entity id and one path whose first
step is the Media type. A bulk action needs one target per Entity id. One sparse
Entity whose path does not land fails the whole request with `InvalidPath`. The
target mixes the Media type into the path even though the Media type is already
known.

Actions drive side effects such as playback queue changes, where the exact
sequence of targets matters. The resolver deduplicates targets, so the caller
cannot express the same Entity twice in a queue. A caller that needs a sequence
from a View has to translate that sequence into action targets.

This spec owns the action target `{ media, id, steps }`, the action context,
the CLI call shape, and `POST /api/x`.

## Solution

> **One `run(ctx)` per request, with every target in `ctx.targets`, in the order
> the caller gave them.**

An action is one side-effecting command over an ordered list. It can need to
see every target at once, act on them together, and depend on their order.
Logic evaluates one Entity at a time, is pure, and is cached per Entity. The two
jobs have different run rules.

The action target is `{ media, id, steps? }`. Each target names one Entity and
an optional `Steps` path inside that Entity. Omitted `steps` and `steps: []` are
the identity path and select the whole Entity object. A non-empty `steps`
selects the value at that path, or `nil` when the path does not land.

`ctx.targets` keeps the request order and keeps every duplicate target. One
full-Lock table is shared by all targets for the same Entity in one request.
Every client uses the same `/api/x` call and gets the same response for
`execute: false`.

This spec owns the action target shape. `specs/locator` owns the **Locator**,
**Step**, and **Steps** vocabulary that its `steps` path uses.

## User Stories

1. As an action author, I want `run(ctx)` called once per request, so that one
   command can cover every target the caller selected.
2. As an action author, I want every target in `ctx.targets`, so that I can act
   on them together instead of once per call.
3. As an action author, I want `ctx.targets` in the order the caller gave them,
   so that a sequence command is reproducible and I can rely on position.
4. As an action author, I want duplicate targets kept in place, so that a
   playback queue can play the same Entity twice.
5. As an action author, I want each target entry to carry the full **Lock**
   envelope, so that I can read the Entity and still walk up to the root.
6. As an action author, I want omitted `steps` and `steps: []` to give the
   unwrapped Lock, so that a target can carry the whole Entity object as its
   value.
7. As an action author, I want a non-empty `steps` to give the value at that
   path or `nil`, so that a sparse **Entity** still produces a target I can skip
   or report.
8. As an action author, I want `value` to always be `d.get(lock[media], steps)`,
   so that one formula covers every target.
9. As an action author, I want `ctx.options` to be the words after `--`, so that
   a CLI caller passes arguments without a second syntax.
10. As an action author, I want `ctx.isatty` to say whether standard input is a
    terminal, so that an interactive action can refuse to run in a pipe.
11. As an action author, I want a raised error to fail the whole request, so that
    a half-applied change is never reported as success.
12. As an action author, I want `d.action(name, { label?, description?, run })`
    with strict keys, so that a typo fails the configuration load.
13. As a config author, I want the action name to be a unique `[a-z0-9_]+`
    identifier, so that it never collides with the dot-path notation.
14. As a client developer, I want `INIT` and `LOGIC_UPDATE` to carry a flat
    `ActionMap`, so that a UI knows which actions exist and what to label them.
15. As a client developer, I want `POST /api/x` to take
    `{ name, targets, options?, execute }`, so that one request covers both
    "run it here" and "resolve it for me".
16. As a client developer, I want `execute: false` to return the resolved locks
    and coordinates, so that a CLI can run the action in the caller's terminal.
17. As a client developer, I want an unknown action to be `404`, so that a
    client mistake fails loudly.
18. As a client developer, I want `execute: false` to answer every client the
    same way, so that a browser and a CLI use one API.
19. As a client developer, I want to get row order from a View and send concrete
    targets to an action, so that the sequence has one owner.
20. As a CLI user, I want `-t LOCATOR ID`, so that a lock-rooted locator and an
    Entity id name one concrete target.
21. As a CLI user, I want `-l FILE [LOCATOR]`, so that a lock file on disk is a
    target without me knowing its id.
22. As a CLI user, I want repeated `-t` and `-l` to keep their written order and
    duplicates, so that the targets reach the action exactly as I typed them.
23. As a CLI user, I want the action to run in my terminal, so that interactive
    actions keep my working directory and standard input.
24. As a Daemon maintainer, I want resolution to read the in-memory index and
    never disk, so that a target cannot disagree with what the index serves.
25. As a Daemon maintainer, I want one lock load per distinct `(media, id)` per
    request, so that duplicate targets share memory and no more.

## Implementation Decisions

### 1. Declaration

`d.action(name, { label?, description?, run })`. The name is a unique
`[a-z0-9_]+` identifier that contains at least one non-digit. Unknown keys are
rejected. `label` and `description` are static non-empty strings. `run` is
required and must be a function. The `ActionMap` broadcast on `INIT` and
`LOGIC_UPDATE` is a flat `{ [name]: { label?, description? } }`. If `label` or
`description` is absent, the wire omits the key.

### 2. The action target

This spec owns the action target:

```
ActionTarget = { media: string, id: string, steps?: Step[] }
```

- `media` is required, non-empty, and a declared **Media type**.
- `id` is required, non-empty, and names one **Entity** of that **Media type**.
  `null` is rejected.
- `steps` is optional. It is a `Steps` list inside the entity and may be empty.
  An omitted `steps` means `nil` in `ctx`. `null` is rejected.
- `steps` uses the `Steps` type from `specs/locator`.
- A target has the keys `media`, `id`, and optional `steps`. Any other key is a
  `400`.

`steps` gives these value modes:

| `steps` | `value` |
| --- | --- |
| omitted (`nil`) | the unwrapped **Lock**, `lock[media]`, which is the whole entity object |
| `[]` | the unwrapped **Lock**, `lock[media]`, which is the whole entity object |
| `[steps]` | the value at `steps` inside `lock[media]`, or `nil` when absent |

`lock` is always the full **Lock** envelope, `{ [media] = ... }`, in every mode.
`value` is always `d.get(lock[media], steps)`.

### 3. One run, every target

The resolver maps each request target to one context target and calls `run(ctx)`
**once**, with all of them in `ctx.targets`.

Order is part of the contract. The request carries a list of targets.
`ctx.targets` has one entry per request target, in the same order. Duplicate
targets keep their positions. A duplicate target adds an entry and shares the
lock table of its Entity.

An empty target list is an empty `ctx.targets`, and the action still runs,
because an action can legitimately do something without a target, such as open a
fixed directory.

A raised error fails the whole request.

### 4. `ctx`

```
ctx = {
  targets = { { media, id, steps, lock, value }, ... },
  options = { "..." },
  isatty  = true | false,
}
```

- `media` is the **Media type** the target names.
- `id` is the **Entity** id the target names.
- `steps` is the wire `steps` list inside the entity. It is `nil` when the
  request omitted it, and an empty list when the request sent `[]`.
- `lock` is the full **Lock** envelope, `{ [media] = ... }`, shared by every
  target of the same **Entity** in this request. The resolver loads and calls
  the **Entity**'s full-lock Lua bytecode chunk once per `(media, id)`, so each
  request gets a fresh table and a hook cannot poison the next request.
- `value` is `d.get(lock[media], steps)`. It is a reference into the shared
  lock table, not a copy. Omitted `steps` and `steps: []` give `lock[media]`,
  the whole entity object. A non-empty `steps` gives the value at that path
  inside `lock[media]`, or `nil` when the Lock holds nothing there.
- `ctx` carries the structured `media`, `id`, and `steps` that came from the
  wire. The compact locator string is a text form.
- `targets` is ordered as described above, with one entry per request target and
  duplicates preserved.

### 5. Resolution

Resolution runs against the in-memory index, never against disk.

- The request shape is checked first: unknown keys, a missing or non-string
  `media` and `id`, and a `null` or malformed `steps` are `400`.
- The **Media type** must be one the configuration declares, else `400`.
- `id` must be a non-empty string, else `400`.
- `steps` is optional. Omitted is valid. A present list must be well formed,
  else `400`. A step is well formed when it is a non-empty key or a 1-based
  index at most `2^53 - 1`. An empty `steps` list is valid. `null` is a `400`.
  Steps are not checked against a declared data schema.
- The **Entity** must be indexed, else `404` for the whole request.
- `steps` never filters entities. A well-formed step that does not land gives
  `value = nil` for that target. The target still reaches the action.
- Each request target produces one context target. Duplicate targets each
  produce an entry in order.
- When the request will execute, the full-lock bytecode chunk is loaded and
  called once per distinct `(media, id)`. Every target of that **Entity** shares
  the resulting table.

### 6. `POST /api/x`

```
{ name, targets?, options?, execute? }
```

`targets` defaults to an empty list, `options` accepts a list of strings or
`null`, and `execute` defaults to `true`. Unknown fields are rejected.

- Unknown action: `404`.
- `execute: true`: resolve, then run once with every target, then answer
  `{ "status": "ok" }`, or `500` with the action's error.
- `execute: false`: resolve and return `ActionTargets` to every caller. The
  response holds one lock per distinct `(media, id)` from `raw_json` and the
  target coordinates in request order, duplicates included. This path loads no
  bytecode and runs no Lua:

```json
{
  "locks": [ { "album": { "id": "Artist - Album" } } ],
  "targets": [
    {
      "media": "album",
      "id": "Artist - Album",
      "steps": ["tags", "genre"],
      "lock_index": 1
    },
    {
      "media": "album",
      "id": "Artist - Album",
      "lock_index": 1
    }
  ]
}
```

  `lock_index` is the 1-based index of the target's lock in `locks`. Duplicate
  targets point at the same lock. The response omits `steps` when the request
  omitted it, and carries the list otherwise.
- An empty target list resolves to nothing and still runs the action.

### 7. The CLI

```
datamile x <NAME> [-t LOCATOR ID]... [-l FILE [LOCATOR]]... [-- OPTION...]
```

- `<NAME>` comes first so `-l`'s optional second value is unambiguous.
- `-t` takes two values: a lock-rooted locator and an Entity id. The locator
  names the Media type and the steps inside the entity. `-t album <id>` omits
  `steps` and gives the unwrapped Lock. `-t album.tags.genre <id>` gives that
  value path.
- The pure `expand_locator` turns the locator into `media` and `steps`. It loads
  no configuration and does not know which media types exist. The CLI loads the
  configuration once to run the action. An unknown media type, an unknown id, or
  a malformed steps list comes back as a server `400` or `404`. The wire request
  carries `media`, `id`, and optional `steps`.
- `-l` reads a lock file, takes the **Media type** from the envelope and the id
  from the lock. Without a locator it omits `steps` and gives the unwrapped
  Lock. With a locator it gives the value at that path. A locator whose Media
  type differs from the lock envelope fails in the CLI before the request.
- Neither flag: one `*.lock.json` in the working directory is the target, none
  means an empty target list, several are ambiguous and fail.
- Repeated `-t` and `-l` keep their written order and duplicates.
- The CLI sends `execute: false`, receives the resolved targets in order, and
  runs the action once with all of them in its own process, so the action keeps
  the caller's terminal and working directory. A failure exits non-zero.
- The CLI builds each context target from the response: `lock` is
  `locks[lock_index - 1]`, `value` is `d.get(lock[media], steps)`, and `media`,
  `id` and `steps` pass through. A step that does not land gives `value = nil`.

### 8. The web app

A click sends one target with the steps the action needs, with `execute: true`.
`steps: []` is the default for an action that works on the whole Entity. The
action map on `INIT` and `LOGIC_UPDATE` decides which buttons exist and what
they are labelled.

### 9. Cost

Each request target costs one entry in `ctx.targets`. Each distinct
`(media, id)` costs one lock load and one lock table, shared by every target for
that Entity. Duplicate targets add entries in the request and the context and
share the lock table. The client gets the sequence from a View and sends the
concrete targets in that order.

## Testing Decisions

- **What makes a good test:** a real action over a real index, asserting what
  the action observed and what the caller got back. A test never inspects the
  resolver's internals.
- **Seam 1, the run contract.** The existing `datamile-domain` tests for
  `MediaVm::execute_action`: targets with omitted `steps`, `steps: []`, and a
  non-empty `steps`; the value modes; `nil` for a path that does not land;
  request order;
  duplicate targets preserved; one shared `lock` reference per `(media, id)`; a
  fresh lock table per request; and `options` and `isatty` passed through.
- **Seam 2, the Daemon.** The existing `TestServer` tests for `POST /api/x`:
  empty-steps and value targets; a `400` for a missing media type, an empty
  media type, a missing id, an empty id, `id: null`, `steps: null`, a malformed
  steps list, and an unknown field; an omitted `steps` giving `nil` steps and
  the whole entity; `404` for an unknown action or id; a `200` with the
  unwrapped Lock for `steps: []`; a `200` with
  `value = nil` for a well-formed step that does not land; `ActionTargets` on
  `execute: false` with deduplicated locks and duplicate targets in order
  sharing `lock_index`; an empty target list running once with no targets; and
  the same `execute: false` response with `Origin` or `Sec-Fetch-Site` headers
  as without them.
- **Seam 3, the CLI.** The existing `x_cli` end-to-end tests: `-t LOCATOR ID`,
  repeated `-t` preserving order and duplicates, `-l` with and without a
  locator, the working directory fallback, `--` options, a path that does not
  land reaching the action as `nil`, a `-t` locator without an id failing, and a
  failed run exiting non-zero.
- **Seam 4, the web app.** The existing `api.test.ts`: the posted body carries
  `media`, `id`, `steps: []`, and `execute: true`.
- **No new seams.** All four exist.

## Out of Scope

- Batching, in the sense of one run per target or one run per batch. The
  contract is one run with every target.
- Streaming or paginated resolution for a target list. The request resolves in
  one pass and one response.
- Coordinate-only resolution, where the CLI reads each lock from disk instead of
  receiving it.
- `d.x`, invoking an action from Lua configuration.
- Wildcard steps inside a path. A path names one exact chain. To select every
  element of a list, name the list itself.
- Schema validation of step paths. Steps are checked for syntax only. A
  well-formed path that finds nothing gives `nil`.
- Client-type checks on `execute: false`. Every client gets the same response.
- Targets that name a set or a Media type without an id.
- Predicate targets and server-side set-to-sequence expansion.
- Target deduplication.
- The view request and tree, which `specs/api-view` owns.
- The query and view API in `specs/api-view`.

## Further Notes

- **Logic and actions have different run rules.** Logic runs per Entity, is
  pure, and uses per-read bytecode chunks. Actions run per request, are
  side-effecting, and are ordered, and use the always-present full-lock chunk.
- **An action that only reads `ctx.targets[1]`** is a single-target action. It is
  correct when the caller sends one target, and it ignores the rest when the
  caller sends many. That is the author's choice under this contract.
- **Action names are matched exactly as written.** A name with a dash fails
  instead of reaching another action.
- **A View owns order.** The client gets the row sequence from a View and sends
  concrete targets to the action in that sequence.
- **Duplicate targets share one lock table.** The action sees every duplicate
  entry and can still mutate one shared Lock table for that Entity in the
  request.
- **`value` is a reference.** `ctx.targets[i].value` is
  `d.get(lock[media], steps)`, a reference into the shared lock table, not a
  copy. A target with no steps returns `lock[media]` with no walk.
- **The full Lock envelope is always `ctx.targets[i].lock`.** `value` is the
  entity object for omitted `steps` and `steps: []`, and the path value for
  non-empty `steps`.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented:

- **Action target**: `{ media, id, steps? }`. `steps` is optional. An omitted
  `steps` and `steps: []` select the unwrapped Lock, the whole Entity object. A
  non-empty `steps` selects one value path.
- **Action context**: `{ targets, options, isatty }`. Each target carries
  `media`, `id`, optional `steps`, `lock`, and `value`, in request order with
  duplicates preserved.
