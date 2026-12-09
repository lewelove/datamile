# The target definition: a path first, an optional id second

## Problem Statement

A **Target** is how a caller says which part of the index it means. Today the
type is `[id, path]`: the id comes first and is mandatory.

Four things follow.

**A whole **Media type** cannot be named.** Every target must carry one
**Entity** id, so "every album" is not expressible. A bulk operation has to
enumerate ids the caller should not need to know.

**The order reads backwards.** Every other place spells a path first and
narrows afterwards: `d.get(target, "album.tags.genre")`, the dot notation in
configuration, and the way a person says it out loud. The wire and the CLI spell
the id first, so a reader has to keep two orders in their head.

**A bare id is ambiguous.** Because an id is only unique within its **Media
type**, a caller that supplies an id alone forces the resolver to search every
**Media type** for it. The search is invisible, and a collision between an album
and a film id would be decided by lookup order.

**Configuration and requests use different shapes for the same idea.** A Logic
unit will declare a path with no id, an action request needs a path and an id,
and the two cannot share a type today because the id is mandatory.

## Solution

One type, `{ path, id? }`, with the path first and the id optional.

- `path` is mandatory, and its first step names the **Media type**.
- `id` is optional. Present, it narrows the set to one **Entity**. Absent, the
  target means every **Entity** of that **Media type**.
- The same path notation is used in configuration, in `d.get`, in the CLI and on
  the wire.
- A configuration declaration carries a path and never an id, because a unit
  that applies to one **Entity** is a mistake.

One target denotes a set of values. Logic reads the set; an action changes it.
Nothing else needs to be defined per caller.

## User Stories

1. As a CLI user, I want `-t album` to mean every album, so that a bulk command
   does not require me to enumerate ids.
2. As a CLI user, I want `-t album 'Artist - Album'` to mean one album, so that
   narrowing a target is a second value rather than a second flag.
3. As a CLI user, I want the path first in every flag and every request, so that
   I never have to remember which position the id sits in.
4. As a CLI user, I want a path whose first segment is not a declared **Media
   type** to fail before anything runs, so that a typo cannot resolve to an
   empty set and look like a success.
5. As a client developer, I want a target to be a JSON object with a required
   path and an optional id, so that each field says what it is and an absent id
   needs no placeholder.
6. As a client developer, I want the same target shape in `POST /api/x`, in
   `POST /api/view` and in a View response, so that one client type covers both
   directions.
7. As a client developer, I want an id that does not exist to be a `404` and a
   path that does not resolve to be a `400`, so that a missing **Entity** and a
   wrong path are told apart.
8. As a client developer, I want an empty target list to mean "nothing", so that
   a request that resolves to nothing is a no-op rather than an error.
9. As a config author, I want a Logic unit to declare a path with no id, so that
   the shape cannot express "this unit applies to one **Entity**".
10. As a config author, I want the loader to reject an id in a configuration
    target, so that the mistake is caught at load instead of shipping.
11. As a config author, I want the first path step to be the **Media type**, so
    that a target and a `d.get` path are the same spelling.
12. As a config author, I want a path to be validated against the schema, so
    that a wrong tag or **Node** name fails the load.
13. As a Daemon maintainer, I want the resolver to expand a target into concrete
    values from the in-memory index, so that it never reads a **Lock** from
    disk.
14. As a Daemon maintainer, I want the **Media type** to come from the path, so
    that the resolver never searches **Media types** for an id.
15. As a Daemon maintainer, I want path validation to be one function shared by
    the wire, the CLI and configuration, so that the three cannot drift.
16. As a Daemon maintainer, I want `path` steps to stay 1-based for indexes and
    0-based for the step list, documented once, so that no layer converts
    between them.
17. As a Daemon maintainer, I want an index of `0` or above `2^53 - 1` rejected,
    so that a Lua number and a Rust `usize` read the same path the same way.
18. As an action author, I want a bulk target to reach `run(ctx)` as a set of
    concrete targets, so that I never see a wildcard in `ctx`.
19. As a web app user, I want a button that acts on every album to send one
    target instead of a list of ids, so that the request does not grow with the
    library.
20. As a reader of this repository, I want one document that defines a target,
    so that the action and Logic specs can reference it instead of each
    describing it differently.

## Implementation Decisions

### 1. The shape

```
Target = { path: PathStep[], id?: string }
PathStep = Key(string) | Index(usize)      // index is 1-based
```

- `path` is never empty. Its first step must be a `Key`, and that key is the
  **Media type**.
- Every key step is non-empty.
- Every index step is at least `1` and at most `2^53 - 1`, the largest whole
  number a Lua number holds exactly.
- `id`, when present, is non-empty.

The step list is a Rust vector, so the first step is `path[0]`. The *indexes*
inside it are 1-based. The documentation states both once, and no layer converts
between them.

### 2. One target is one set of values

Selection is one rule, used by every caller:

- the first path step picks the **Media type**;
- `id`, when present, narrows the set to that one **Entity**;
- the remaining steps pick a value inside each selected **Entity**;
- a step that does not land on a selected **Entity** is a `400`, not an empty
  set.

A caller that selects **Entities** rather than values uses the entity-level
target, whose path is the media type alone. `specs/view-api` is such a caller and
rejects a deeper path, and `specs/actions` accepts any depth.

| Target | Set |
| --- | --- |
| `{ path = ["album"] }` | every album, whole **Lock** entity |
| `{ path = ["album"], id = "Artist - Album" }` | one album, whole **Lock** entity |
| `{ path = ["album", "tags", "genre"] }` | the genre of every album |
| `{ path = ["album", "nodes", "track", 1] }` | the first track of every album |

### 3. The wire

A target is a JSON object:

```json
{ "path": ["album"] }
{ "path": ["album", "tags", "genre"] }
{ "path": ["album"], "id": "AFX - 2005 - Hangable Auto Bulb" }
```

`path` is required and is an array of strings and positive numbers. `id` is
optional, and absent or `null` both mean every **Entity** of the media type. A
field the object does not declare is an error, so a typo fails by name instead
of shifting a position.

A request carries a list of targets. An empty list is a valid empty set: nothing
is selected, and an action does nothing. That is the write default: an action
changes nothing unless a target names it.

An array form, `[path]` or `[path, id]`, was considered and dropped. "No id"
becomes a length the reader has to know, `[["album"]]` and `["album"]` are easy
to confuse, and the object maps one-to-one onto the target a hook context
carries.

### 4. The CLI

`-t PATH [ID]`, repeatable and interleavable:

```
datamile x add_tag -t album
datamile x add_tag -t album 'AFX - 2005 - Hangable Auto Bulb'
datamile x add_tag -t album -t film
```

- The CLI keeps the positional form for typing and builds the object request,
  so the wire has one shape and the shell has another.
- One value is a path; two values are a path and an id.
- `-t album film` therefore means path `album`, id `film`. Two targets are two
  `-t` flags, and the help text says so.
- A bare id is not expressible anywhere, because a target always names its
  **Media type** first. That is the point: the resolver never searches.
- `-l FILE [PATH]` still builds a target from a lock file: the media type comes
  from the lock envelope, the id from the lock, and the path from the optional
  argument or the media type alone.

### 5. Resolution

The resolver expands a target against the in-memory index, never against disk.

- No id: every **Entity** of the **Media type**.
- With an id: that **Entity**, or `404` when it is not indexed.
- The path is walked on the stored **Lock** text. A step that does not land is a
  `400` that names the step and the **Entity**.
- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- Targets are deduplicated by `(Media type, id)` in first-reference order, so a
  target that a broader target already covers adds nothing. `album`, then one
  album, then `film` resolves to every album and every film, and each **Lock**
  is held once per **Entity**.

### 6. Configuration carries paths, never ids

A Logic unit declares a path, or a list of paths. The loader rejects an id in a
configuration target with a message that says a unit that applies to one
**Entity** is a mistake. The action and Logic specs both reference this
document for the path shape and define only their own use of it.

### 7. What this changes

The code carries a target as the 2-tuple `[id, path]`, rejects an empty id,
orders the CLI flag as `-t <ID> <PATH>`, and sends a target over the wire as
that tuple. This document changes all four points: an object on the wire, the
path first, an optional id, and `-t PATH [ID]`.

Everything else in the action contract stands: one `run(ctx)` per request with
every resolved target in `ctx.targets` in first-reference order, resolution from
the in-memory `raw_json`, deduplicated `ActionTargets`, the `-l` rules and the
`cwd` fallback. See `specs/actions`.

## Testing Decisions

- **What makes a good test:** a real request or a real command, asserting what a
  caller sees: the resolved set, the status code, the error text. A test never
  inspects how the target is stored internally.
- **Seam 1, the type itself.** The existing `datamile-lock` unit tests cover
  parsing and validation: an empty path, an empty key, an index of `0`, an index
  above the limit, a leading zero, a non-key first step, an empty id. They also
  cover the wire round-trip of a target with an id, without an id, and with
  `"id": null`.
- **Seam 2, the CLI.** The existing `x_cli` end-to-end tests cover
  `-t PATH`, `-t PATH ID`, repeated `-t`, an unknown **Media type**, and the
  `-l` form. They assert the resolved ids, not the flag parsing.
- **Seam 3, the Daemon.** The existing `TestServer` tests cover a bulk target
  expanding to every **Entity**, a missing id returning `404`, a bad path
  returning `400`, and an empty target list doing nothing.
- **Seam 4, configuration.** The existing `MediaVm` load tests cover a Logic
  unit's path and the rejection of an id in a configuration target.
- **No new seams.** Three of the four already exist, and the fourth is the
  config load seam the Logic spec already uses.
- **Prior art:** `crates/datamile-lock/src/path.rs` tests, `x_cli`,
  `crates/datamile-tests`, and `crates/datamile-domain/src/lua_tests.rs`.

## Out of Scope

- How many targets one action call receives. A bulk target can expand to
  hundreds of **Entities**, and the action contract is still one `ctx` with
  every target in it. That decision belongs to the action spec and is still
  open.
- Wildcards. A target names one exact path; "every element of a list" is
  expressed by naming the list itself.
- `EntityKey`, which stays the `(Media type, dir)` pair used by discovery, state
  and the watcher. A target is not an entity key.
- The query and view API redesign in the `logic` spec.

## Further Notes

- **Two 1-based rules, one document.** Path *index steps* are 1-based because
  Lua and the wire both read them that way. The *step list* is a vector and
  starts at `0`. The old spelling `path[1]` for the media type meant "the first
  step" and is now written `path[0]` to avoid mixing the two.
- **The id is the only optional part.** Everything else is mandatory, so a
  malformed target cannot be half-valid.
- **Bulk targets change the scale of an action.** `-t album` over 953 albums
  resolves 953 concrete targets, and the action contract hands all of them to one
  `run(ctx)`. The action spec states that cost: one lock per **Entity**, in
  memory for the Daemon and on the wire for the CLI, with no hidden batching and
  no hidden cap.
