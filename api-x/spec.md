# The action contract: one run, every target, in the order given

## Problem Statement

Today an action target is a `[id, path]` pair. `TargetKey` holds one id and one
`Vec<PathStep>`, and the first step of the path is the **Media type**. The
resolver requires the media type to be registered, requires the Entity to be
indexed, parses the lock, and calls `lock.validate_path` on every target. If one
step does not land, the whole request fails with `InvalidPath`.

That shape has four problems for a caller:

- A bulk action needs one target per Entity id. There is no target that says
  "every album".
- One sparse Entity whose path does not land fails the whole request. A bulk
  action cannot skip a missing value.
- The target mixes the Media type into the path even though the Media type is
  already known.
- The view target and the action target are forced into the same shape even
  though they need different fields.

The CLI follows the same shape with `-t ID PATH` and `-l FILE [PATH]`. The
`execute: false` response returns the locks and the target coordinates. The
action context carries `path`, `lock`, and `value`.

This spec owns the action target `{ media, id?, steps? }`, the action context,
the CLI call shape, and `POST /api/x`.

## Solution

> **One `run(ctx)` per request, with every resolved target in `ctx.targets`, in
> the order the caller gave them.**

An action is one side-effecting command over a set. It can need to see every
target at once, act on them together, and depend on their order. Logic evaluates
one Entity at a time, is pure, and is cached per Entity. The two jobs have
different run rules.

The action target is `{ media, id?, steps? }`. A target without `id` expands to
every Entity of that Media type. A target with `steps` points at one value in
the Entity. A step that does not land gives `nil`, so one sparse Entity does not
break a bulk request. Every client uses the same `/api/x` call and gets the same
response for `execute: false`.

This spec owns the action target shape. `specs/locator` owns the **Locator**,
**Step**, and **Steps** vocabulary that its `steps` path uses.

## User Stories

1. As an action author, I want `run(ctx)` called once per request, so that one
   command can cover every target the caller selected.
2. As an action author, I want every resolved target in `ctx.targets`, so that I
   can act on them together instead of once per call.
3. As an action author, I want `ctx.targets` in the order the caller gave them,
   so that a batch command is reproducible and I can rely on position.
4. As an action author, I want a bulk target expanded in place and duplicates
   dropped at their first reference, so that `-t album -t film` keeps every
   album before every film and one album named twice is not acted on twice.
5. As an action author, I want each target entry to carry the full **Lock**
   envelope and the value at `steps`, so that I can act on the value and still
   walk up to the root.
6. As an action author, I want the resolved value at `steps` to be `nil` when
   the **Lock** holds nothing there, so that a sparse **Entity** still produces
   a target I can skip or report.
7. As an action author, I want `ctx.options` to be the words after `--`, so that
   a CLI caller passes arguments without a second syntax.
8. As an action author, I want `ctx.isatty` to say whether standard input is a
   terminal, so that an interactive action can refuse to run in a pipe.
9. As an action author, I want a raised error to fail the whole request, so that
   a half-applied change is never reported as success.
10. As an action author, I want `d.action(name, { label?, description?, run })`
    with strict keys, so that a typo fails the configuration load.
11. As a config author, I want the action name to be a unique `[a-z0-9_]+`
    identifier, so that it never collides with the dot-path notation.
12. As a client developer, I want `INIT` and `LOGIC_UPDATE` to carry a flat
    `ActionMap`, so that a UI knows which actions exist and what to label them.
13. As a client developer, I want `POST /api/x` to take
    `{ name, targets, options?, execute }`, so that one request covers both
    "run it here" and "resolve it for me".
14. As a client developer, I want `execute: false` to return the resolved locks
    and coordinates, so that a CLI can run the action in the caller's terminal.
15. As a client developer, I want an unknown action to be `404`, so that a
    client mistake fails loudly.
16. As a client developer, I want `execute: false` to answer every client the
    same way, so that a browser and a CLI use one API.
17. As a CLI user, I want `-t LOCATOR [ID]`, so that `-t album` names every
    album, `-t album <id>` names one, and `-t album.tags.genre` names a value.
18. As a CLI user, I want `-l FILE [LOCATOR]`, so that a lock file on disk is a
    target without me knowing its id.
19. As a CLI user, I want repeated `-t` and `-l` to keep their written order, so
    that the targets reach the action exactly as I typed them.
20. As a CLI user, I want the action to run in my terminal, so that interactive
    actions keep my working directory and standard input.
21. As a Daemon maintainer, I want resolution to read the in-memory index and
    never disk, so that a target cannot disagree with what the index serves.
22. As a Daemon maintainer, I want one target to cost one lock, so that a bulk
    target costs memory proportional to the number of **Entities** and no more.

## Implementation Decisions

### 1. Declaration

`d.action(name, { label?, description?, run })`. The name is a unique
`[a-z0-9_]+` identifier that contains at least one non-digit. Unknown keys are
rejected. `label` and `description` are static non-empty strings. `run` is
required and must be a function. The `ActionMap` broadcast on `INIT` and
`LOGIC_UPDATE` is a flat `{ [name]: { label?, description? } }`.

### 2. The action target

This spec owns the action target:

```
ActionTarget = { media: string, id?: string, steps?: Step[] }
```

- `media` is required, non-empty, and a declared **Media type**.
- `id` is optional. Present, it is a non-empty string and narrows the set to one
  **Entity**. Absent, it means every **Entity** of that **Media type**. `null`
  is rejected.
- `steps` is optional. Present, it is a non-empty `Steps` list inside the
  entity. Absent means the whole entity. An empty `steps` list is rejected, so
  an entity target has one spelling.
- `steps` uses the `Steps` type from `specs/locator`.
- A target has exactly the keys `media`, optional `id`, and optional `steps`.
  Any other key is a `400`.

The two optional fields give four cases, named by presence:

| `id` | `steps` | Name | Selects |
| --- | --- | --- | --- |
| absent | absent | wildcard entity target | every entity of the media type, whole entity |
| present | absent | concrete entity target | one entity, whole entity |
| absent | present | wildcard value target | the value at steps in every entity of the media type |
| present | present | concrete value target | the value at steps in one entity |

- **entity target** means no `steps`. **value target** means it has `steps`.
- **wildcard target** means no `id`. **concrete target** means it has `id`.

A wildcard target expands into concrete targets, so no wildcard reaches a hook.

### 3. One run, every target

The resolver turns the request's targets into concrete targets and calls
`run(ctx)` **once**, with all of them in `ctx.targets`.

Order is part of the contract. The request carries a list of targets. Each is
expanded in place, in the order it appears. A bulk target expands in identity
order: Media type, then id. Duplicates are dropped at their first reference. So:

```
-t album -t film 'Stalker'
  → every album, then the film 'Stalker'

-t album 'AFX - 2005 - Hangable Auto Bulb' -t album
  → that album, then the rest of the albums
```

A target that resolves to nothing contributes nothing and does not shift the
others. A wildcard target expands to every matching **Entity**. A target with
`id` resolves to that one Entity. Expanded targets are deduplicated by
`(media, id, steps)`, and each **Lock** is held once per `(media, id)`. An empty
target list is an empty `ctx.targets`, and the action still runs, because an
action can legitimately do something without a target, such as open a fixed
directory.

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
- `id` is the resolved **Entity** id. It is always present in `ctx`, because
  resolution expands wildcard targets.
- `steps` is the wire `steps` list inside the entity, or `nil` for an entity
  target.
- `lock` is the full **Lock** envelope, `{ [media] = ... }`, shared by every
  target of the same **Entity** in this request. The resolver loads and calls
  the **Entity**'s full-lock Lua bytecode chunk once per `(media, id)`, so each
  request gets a fresh table and a hook cannot poison the next request.
- `value` is the value at `steps` inside `lock[media]`, or `nil` when the lock
  holds nothing there. For an entity target `steps` is `nil` and `value` is the
  whole entity.
- `ctx` carries the structured `media`, `id`, and `steps` that came from the
  wire. The compact locator string is a text form.
- `targets` is ordered as described above, and one entry per resolved target.

### 5. Resolution

Resolution runs against the in-memory index, never against disk.

- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- `steps` must be well formed, else `400` before any entity is read. A step is
  well formed when it is a non-empty key or a 1-based index at most
  `2^53 - 1`. Steps are not checked against a declared data schema.
- No id: every **Entity** of that **Media type**, in identity order.
- With an id: that **Entity**, or `404` when it is not indexed.
- `steps` never filters entities. A well-formed step that does not land gives
  `value = nil` for that entity. The entity still produces a target.
- Targets are deduplicated by `(media, id, steps)` in first-reference order. A
  wildcard entity target and a concrete entity target on one **Entity** collapse
  to one entry. An entity target and a value target on the same **Entity** both
  survive because `steps` differs.
- When the request will execute, the full-lock bytecode chunk is loaded and
  called once per `(media, id)`, and every target of that **Entity** shares the
  resulting table.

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
  response holds the deduplicated locks from `raw_json` and the target
  coordinates in order, so the caller runs the action itself. This path loads no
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
    }
  ]
}
```

  `steps` is absent for an entity target. `lock_index` is the 1-based index of
  the target's lock in `locks`.
- An empty target list resolves to nothing and still runs the action.

### 7. The CLI

```
datamile x <NAME> [-t LOCATOR [ID]]... [-l FILE [LOCATOR]]... [-- OPTION...]
```

- `<NAME>` comes first so `-l`'s optional second value is unambiguous.
- `-t` takes one or two values: a lock-rooted locator, or a locator and an id.
  A locator that names only the Media type gives an entity target. Repeated `-t`
  is repeated targets, and the help says that `-t album film` is a locator and an
  id, not two locators.
- The pure `expand_locator` turns the locator into `media` and `steps`. The CLI
  does not load the configuration or know which media types exist. An unknown
  media type or a malformed steps list comes back as a server `400`. The wire
  request carries `media`, optional `id`, and optional `steps`.
- `-l` reads a lock file, takes the **Media type** from the envelope and the id
  from the lock, and uses the optional value as the lock-rooted locator. A
  locator that names only the Media type gives an entity target. A locator whose
  Media type differs from the lock envelope fails in the CLI before the request.
- Neither flag: one `*.lock.json` in the working directory is the target, none
  means an empty target list, several are ambiguous and fail.
- The CLI sends `execute: false`, receives the resolved targets in order, and
  runs the action once with all of them in its own process, so the action keeps
  the caller's terminal and working directory. A failure exits non-zero.
- The CLI builds each context target from the response: `lock` is
  `locks[lock_index - 1]`, `value` is `lock[media]` at `steps` or the whole entity
  when `steps` is absent, and `media`, `id` and `steps` pass through. A step that
  does not land gives `value = nil`.

### 8. The web app

A click sends one target, `{ "media": "album", "id": "<id>" }`, with
`execute: true`. The action map on `INIT` and `LOGIC_UPDATE` decides which
buttons exist and what they are labelled.

### 9. Cost

A bulk target costs one lock per matching **Entity**, in memory for the Daemon
and on the wire for the CLI, and one entry in `ctx.targets`. That cost is the
size of the set the caller asked for. Narrowing the target narrows the cost. A
bulk target resolves in one pass and one response.

## Testing Decisions

- **What makes a good test:** a real action over a real index, asserting what
  the action observed and what the caller got back. A test never inspects the
  resolver's internals.
- **Seam 1, the run contract.** The existing `datamile-domain` tests for
  `MediaVm::execute_action`: every target present with `media`, `id`, `steps`,
  `lock` and `value`, their order preserved, the shared `lock` reference from the
  full-lock bytecode chunk, the value at `steps` (or `nil` when absent), a fresh
  lock table per request, and `options` and `isatty` passed through.
- **Seam 2, the Daemon.** The existing `TestServer` tests for `POST /api/x`:
  entity and value targets, a `400` for a missing media type, an empty media
  type, `id: null`, an empty id, an empty `steps` list, and an unknown field,
  `404` for an unknown action or id, a `400` for a malformed steps list, a `200`
  with `value = nil` for a well-formed step that does not land, deduplicated
  `ActionTargets` on `execute: false`, target order preserved across a bulk and
  a single target, an empty target list running once with no targets, and the
  same `execute: false` response with `Origin` or `Sec-Fetch-Site` headers as
  without them.
- **Seam 3, the CLI.** The existing `x_cli` end-to-end tests: `-t LOCATOR`,
  `-t LOCATOR ID`, repeated `-t`, `-l` with and without a locator, the working
  directory fallback, `--` options, written order preserved, a path that does
  not land reaching the action as `nil`, and a failed run exiting non-zero.
- **Seam 4, the web app.** The existing `api.test.ts`: the posted body carries
  the new target shape and `execute: true`.
- **No new seams.** All four exist.

## Out of Scope

- Batching, in the sense of one run per target or one run per batch. The
  contract is one run with every target.
- Streaming or paginated resolution for a bulk target. A bulk target resolves in
  one pass and one response.
- Coordinate-only resolution, where the CLI reads each lock from disk instead of
  receiving it.
- `d.x`, invoking an action from Lua configuration.
- Wildcard steps inside a path. A path names one exact chain. To select every
  element of a list, name the list itself.
- Schema validation of step paths. Steps are checked for syntax only. A
  well-formed path that finds nothing gives `nil`.
- Client-type checks on `execute: false`. Every client gets the same response.
- The view target and projection, which `specs/api-view` owns.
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

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented:

- **Action target**: `{ media, id?, steps? }`. One `Steps` path selects one
  value. An absent `steps` selects the whole Entity.
- **Action context**: `{ targets, options, isatty }`. Each target carries
  `media`, `id`, `steps`, `lock`, and `value`.
