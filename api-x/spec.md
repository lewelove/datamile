# The action contract: one run, every target, in the order given

## Problem Statement

An action is a Lua function that the **Daemon** or the CLI runs over a set of
resolved **Targets**. The contract is implemented and works: one `run(ctx)` per
request, with every resolved target in `ctx.targets`.

Two things are wrong, and neither is the run rule.

**The target shape cannot name a whole Media type.** A target is `[id, path]`
with a mandatory id, so "every album" is not expressible. This spec owns the
action target `{ media, id?, steps? }` and its matrix.

**The previous spec for this area mixed three finished redesigns with the
contract**, so a reader could not tell what is decided and what is history. This
document states the contract only.

## Solution

Keep the run rule exactly as it is, and say why it differs from Logic:

> **One `run(ctx)` per request, with every resolved target in `ctx.targets`, in
> the order the caller gave them.**

Logic evaluates one **Entity** at a time: it is a pure function of one **Lock**,
it is cached per **Entity**, and its result is a contribution to an index. An
action is one side-effecting command over a set: it may want to see every target
at once, act on them together, and depend on their order. Those are different
jobs, so they get different run rules.

This spec owns the action target shape. `specs/target-definition` owns the
**Locator** and **Step** vocabulary that its `steps` path uses.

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
    with strict keys, so that a typo fails the config load.
11. As a config author, I want the action name to be a unique `[a-z0-9_]+`
    identifier, so that it never collides with the dot-path notation.
12. As a client developer, I want `INIT` and `LOGIC_UPDATE` to carry a flat
    `ActionMap`, so that a UI knows which actions exist and what to label them.
13. As a client developer, I want `POST /api/x` to take
    `{ name, targets, options?, execute }`, so that one request covers both
    "run it here" and "resolve it for me".
14. As a client developer, I want `execute: false` to return the resolved locks
    and coordinates, so that a CLI can run the action in the caller's terminal.
15. As a client developer, I want an unknown action to be `404` and a browser
    request with `execute: false` to be `400`, so that a client mistake and a
    security rule are told apart.
16. As a CLI user, I want `-t LOCATOR [ID]`, so that `-t album` names every
    album, `-t album <id>` names one, and `-t album.tags.genre` names a value.
17. As a CLI user, I want `-l FILE [LOCATOR]`, so that a lock file on disk is a
    target without me knowing its id.
18. As a CLI user, I want repeated `-t` and `-l` to keep their written order, so
    that the targets reach the action exactly as I typed them.
19. As a CLI user, I want the action to run in my terminal, so that interactive
    actions keep my working directory and standard input.
20. As a Daemon maintainer, I want resolution to read the in-memory index and
    never disk, so that a target cannot disagree with what the index serves.
21. As a Daemon maintainer, I want one target to cost one lock, so that a bulk
    target costs memory proportional to the number of **Entities** and no more.

## Implementation Decisions

### 1. Declaration

`d.action(name, { label?, description?, run })`. The name is a unique
`[a-z0-9_]+` identifier that is not all digits. Unknown keys are rejected.
`label` and `description` are static non-empty strings. `run` is required and
must be a function. The `ActionMap` broadcast on `INIT` and `LOGIC_UPDATE` is a
flat `{ [name]: { label?, description? } }`.

This is what the code does today and it does not change.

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
- `steps` uses the `Steps` type from `specs/target-definition`.
- A field the object does not declare is a `400`. In particular, `value` and
  `projection` are not action target fields.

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

Order is part of the contract. The request carries a list of targets; each is
expanded in place, in the order it appears, a bulk target expands in identity
order (Media type, then id), and duplicates are dropped at their first
reference. So:

```
-t album -t film 'Stalker'
  → every album, then the film 'Stalker'

-t album 'AFX - 2005 - Hangable Auto Bulb' -t album
  → that album, then the rest of the albums
```

A target that resolves to nothing contributes nothing and does not shift the
others. A wildcard target expands to every matching **Entity**; a target with
`id` resolves to that one entity. Expanded targets are deduplicated by
`(media, id, steps)`, and each **Lock** is held once per `(media, id)`. An empty
target list is an empty `ctx.targets`, and the action still runs, because an
action may legitimately do something without a target, such as open a fixed
directory.

A raised error fails the whole request. There is no partial success.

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
- There is no `locator` field in `ctx`. The compact locator string is a text
  form; `ctx` carries the structured `media`, `id` and `steps` that came from
  the wire.
- `targets` is ordered as described above, and one entry per resolved target.

### 5. Resolution

Resolution runs against the in-memory index, never against disk.

- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- `steps` must be well formed and resolve against the schema of that **Media
  type**, else `400` before any entity is read.
- No id: every **Entity** of that **Media type**, in identity order.
- With an id: that **Entity**, or `404` when it is not indexed.
- `steps` never filters entities. A step that does not land gives `value = nil`
  for that entity; the entity still produces a target.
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
- A browser request with `execute: false`: `400`. Resolving for a browser would
  hand a lock to code that must not run it.
- `execute: true`: resolve, then run once with every target, then answer
  `{ "status": "ok" }`, or `500` with the action's error.
- `execute: false`: resolve and return `ActionTargets`, the deduplicated locks
  from `raw_json` plus the target coordinates in order, so the caller runs the
  action itself. This path loads no bytecode and runs no Lua:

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
  does not load the config or know which media types exist; an unknown media
  type or a schema-invalid steps list comes back as a server `400`. There is no
  `path` in the wire request.
- `-l` reads a lock file, takes the **Media type** from the envelope and the id
  from the lock, and uses the optional value as the lock-rooted locator. A
  locator that names only the Media type gives an entity target. A locator whose
  Media type differs from the lock envelope fails in the CLI before the request.
- Neither flag: one `*.lock.json` in the working directory is the target, none
  means an empty target list, several are ambiguous and fail.
- The CLI sends `execute: false`, receives the resolved targets in order, and
  runs the action once with all of them in its own process, so the action keeps
  the caller's terminal and working directory. A failure exits non-zero.

### 8. The web app

A click sends one target, `{ "media": "album", "id": "<id>" }`, with
`execute: true`. The
action map on `INIT` and `LOGIC_UPDATE` decides which buttons exist and what
they are labelled.

### 9. Cost

A bulk target costs one lock per matching **Entity**, in memory for the Daemon
and on the wire for the CLI, and one entry in `ctx.targets`. That cost is the
size of the set the caller asked for; narrowing the target narrows the cost.
There is no hidden batching and no hidden cap.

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
  type, `id: null`, an empty id, an empty `steps` list, and an unknown field
  such as `projection`, `404` for an unknown action or id, `400` for a
  schema-invalid steps list and for a browser `execute: false`, deduplicated
  `ActionTargets` on `execute: false`, target order preserved across a bulk and
  a single target, and an empty target list running once with no targets.
- **Seam 3, the CLI.** The existing `x_cli` end-to-end tests: `-t LOCATOR`,
  `-t LOCATOR ID`, repeated `-t`, `-l` with and without a locator, the working
  directory fallback, `--` options, written order preserved, and a failed run
  exiting non-zero.
- **Seam 4, the web app.** The existing `api.test.ts`: the posted body carries
  the new target shape and `execute: true`.
- **No new seams.** All four exist.

## Out of Scope

- Batching, in the sense of one run per target or one run per batch. The
  contract is one run with every target, and it stays that way.
- Streaming or paginated resolution for a bulk target. Today a bulk target
  resolves in one pass and one response.
- Coordinate-only resolution, where the CLI reads each lock from disk instead of
  receiving it.
- `d.x`, invoking an action from Lua configuration.
- Wildcards in a target. "Every element of a list" is expressed by naming the
  list.
- The view target, which `specs/api-view` owns, and the media target and
  projection, which `specs/api-media` own.
- The query and view API in `specs/api-view`.

## Further Notes

- **Logic and actions deliberately differ.** Logic is per **Entity**, pure, and
  uses per-read bytecode chunks. Actions are per request, side-effecting, and
  ordered, and use the always-present full-lock chunk. Do not unify the two run
  rules.
- **An action that only reads `ctx.targets[1]`** is a single-target action. It is
  correct when the caller sends one target, and it ignores the rest when the
  caller sends many. That is the author's choice under this contract, not a bug
  the engine can catch.
- **The `-` to `_` rewrite of an action name** is still in the CLI. It is the
  last trace of the old name canonicalisation and should go, so a name with a
  dash fails instead of silently reaching a different action.
