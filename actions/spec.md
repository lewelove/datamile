# The action contract: one run, every target, in the order given

## Problem Statement

An action is a Lua function that the **Daemon** or the CLI runs over a set of
resolved **Targets**. The contract is implemented and works: one `run(ctx)` per
request, with every resolved target in `ctx.targets`.

Two things are wrong, and neither is the run rule.

**The target shape cannot name a whole Media type.** A target is `[id, path]`
with a mandatory id, so "every album" is not expressible. `specs/target-definition`
replaces the shape with `{ path, id? }`, and this contract follows it.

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

The target shape comes from `specs/target-definition`.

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
   envelope and the value at the path, so that I can act on the value and still
   walk up to the root.
6. As an action author, I want `d.get(target.lock, target.path) == target.value`
   to hold, so that the two ways of reading the same place agree.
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
16. As a CLI user, I want `-t PATH [ID]`, so that `-t album` names every album
    and `-t album <id>` names one.
17. As a CLI user, I want `-l FILE [PATH]`, so that a lock file on disk is a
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

### 2. The target

A **Target** is defined by `specs/target-definition`: `{ path, id? }`, the path
mandatory with its first step naming the **Media type**, the id optional and
narrowing to one **Entity**. This document does not restate the shape.

### 3. One run, every target

The resolver turns the request's targets into concrete targets and calls
`run(ctx)` **once**, with all of them in `ctx.targets`.

Order is part of the contract. The request carries a list of targets; each is
expanded in place, in the order it appears, a bulk target expands in index
order, and duplicates are dropped at their first reference. So:

```
-t album -t film 'Stalker'
  → every album, then the film 'Stalker'

-t album 'AFX - 2005 - Hangable Auto Bulb' -t album
  → that album, then the rest of the albums
```

A target that resolves to nothing contributes nothing and does not shift the
others. An empty target list is an empty `ctx.targets`, and the action still
runs, because an action may legitimately do something without a target, such as
open a fixed directory.

A raised error fails the whole request. There is no partial success.

### 4. `ctx`

```
ctx = {
  targets = { { media, id, path, lock, value }, ... },
  options = { "..." },
  isatty  = true | false,
}
```

- `media` is `path[0]`, kept on the entry so a hook does not read the path to
  learn its own **Media type**.
- `lock` is the full **Lock** envelope, `{ [media] = ... }`, shared by every
  target of the same **Entity**.
- `value` is the value at `path`, unwrapped past the envelope, so a root path
  gives the entity and a leaf path gives the scalar.
- `d.get(target.lock, target.path) == target.value` always holds.
- `targets` is ordered as described above, and one entry per resolved target.
- A **Formatter** receives this same context, with `isatty` false, because a
  Formatter is an Action that returns a value. `specs/view-api` owns it.

### 5. Resolution

Resolution runs against the in-memory index, never against disk.

- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- No id: every **Entity** of that **Media type**, in index order.
- With an id: that **Entity**, or `404` when it is not indexed.
- The path is walked on the stored **Lock** text. A step that does not land is a
  `400` naming the step and the **Entity**.
- Targets are deduplicated by `(Media type, id)` in first-reference order, so a
  target a broader one already covers adds nothing. Each **Lock** is therefore
  held once per **Entity**.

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
  plus the target coordinates in order, so the caller runs the action itself.
- An empty target list resolves to nothing and still runs the action.

### 7. The CLI

```
datamile x <NAME> [-t PATH [ID]]... [-l FILE [PATH]]... [-- OPTION...]
```

- `<NAME>` comes first so `-l`'s optional second value is unambiguous.
- `-t` takes one or two values: a path, or a path and an id. Repeated `-t` is
  repeated targets, and the help says that `-t album film` is a path and an id,
  not two paths.
- `-l` reads a lock file, takes the **Media type** from the envelope and the id
  from the lock, and uses the optional value as the path.
- Neither flag: one `*.lock.json` in the working directory is the target, none
  means an empty target list, several are ambiguous and fail.
- The CLI sends `execute: false`, receives the resolved targets in order, and
  runs the action once with all of them in its own process, so the action keeps
  the caller's terminal and working directory. A failure exits non-zero.

### 8. The web app

A click sends one target, `{ "path": ["album"], "id": "<id>" }`, with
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
  `MediaVm::execute_action`: every target present, their order preserved, the
  shared `lock` reference, the unwrapped `value`, the `d.get` identity, and
  `options` and `isatty` passed through.
- **Seam 2, the Daemon.** The existing `TestServer` tests for `POST /api/x`:
  root, node, tag and image targets, `404` for an unknown action or id, `400`
  for a bad path and for a browser `execute: false`, deduplicated
  `ActionTargets` on `execute: false`, target order preserved across a bulk and
  a single target, and an empty target list running once with no targets.
- **Seam 3, the CLI.** The existing `x_cli` end-to-end tests: `-t PATH`,
  `-t PATH ID`, repeated `-t`, `-l` with and without a path, the working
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
- The query and view API in the `logic` spec.

## Further Notes

- **Logic and actions deliberately differ.** Logic is per **Entity**, pure, and
  cached; actions are per request, side-effecting, and ordered. Do not unify the
  two run rules.
- **An action that only reads `ctx.targets[1]`** is a single-target action. It is
  correct when the caller sends one target, and it ignores the rest when the
  caller sends many. That is the author's choice under this contract, not a bug
  the engine can catch.
- **The `-` to `_` rewrite of an action name** is still in the CLI. It is the
  last trace of the old name canonicalisation and should go, so a name with a
  dash fails instead of silently reaching a different action.
