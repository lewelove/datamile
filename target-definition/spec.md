# The target definition: media, optional id, optional steps

## Problem Statement

A **Target** is how a caller says which part of the index it means. Today the
type is `[id, path]`: the id comes first and is mandatory, and the rest is one
array that mixes the **Media type** with the steps inside an entity.

Five things follow.

**A whole Media type cannot be named.** Every target must carry one **Entity**
id, so "every album" is not expressible. A bulk operation has to enumerate ids
the caller should not need to know.

**The media type and the value path are mixed.** The first element of the array
is a **Media type**, and every element after it is a step inside an entity. Every
consumer has to know that positional rule, and validation has to split the array
at index 0 to give two different kinds of error.

**A bare id is ambiguous.** Because an id is only unique within its **Media
type**, a caller that supplies an id alone forces the resolver to search every
**Media type** for it. The search is invisible, and a collision between an album
and a film id would be decided by lookup order.

**Configuration and requests use different shapes for the same idea.** A Logic
unit will declare what it reads with no id, an action request needs a value and
an id, and the two cannot share a type today because the id is mandatory.

**`path` is an overloaded word.** It names filesystem paths, Lua package paths,
Lua table paths and lock paths. The word cannot carry the lock-rooted meaning
without being qualified every time.

## Solution

Two types and one expansion rule.

- A **Locator** is a chain of steps into any table or document: `tags.genre`,
  `release-group.id`, `album.tags.genre`, `nodes.track.1`. It is one string of
  dot-separated keys and 1-based indexes, or the same steps as a list. It knows
  nothing about **Media types** and nothing about locks. `d.get(table, locator)`
  accepts a locator everywhere and stays a generic table reader.
- A **Target** is the wire object `{ media, id?, steps? }`. `media` is the
  **Media type**, `id` is one **Entity** or absent for every **Entity** of that
  type, and `steps` is the chain inside the entity or absent for the whole
  entity. It never carries a locator. It has three independent keys and no
  `path` key.
- A **lock-rooted locator** is a usage, not a type. It is a locator whose root
  table is a lock envelope, so its first step happens to be the **Media type**.
  `expand_locator` is the pure function that reads a lock-rooted locator and
  produces `{ media, steps }`: it takes the first step as `media` and the rest
  as `steps`, checking only that the locator is syntactically valid. It does not
  know which **Media types** exist, so the CLI can call it without loading a
  config. The server validates `media` against the declared types and `steps`
  against that type's schema, and answers `400` when they are wrong.

The CLI, configuration and documentation use the locator string because a
single token is convenient there. The wire and `ctx` use the structured target
because JSON and Lua want typed fields. `d.get` uses locators on any table.

One target denotes a set of values. Logic reads the set; an action changes it.
Nothing else needs to be defined per caller.

## User Stories

1. As a CLI user, I want `-t album` to mean every album, so that a bulk command
   does not require me to enumerate ids.
2. As a CLI user, I want `-t album 'Artist - Album'` to mean one album, so that
   narrowing a target is a second value rather than a second flag.
3. As a CLI user, I want `-t album.tags.genre` to name a value inside every
   album, so that a bulk value operation needs one token.
4. As a CLI user, I want an unknown **Media type** in a locator to be a `400`
   from the server, so that the CLI never needs to know which media types the
   configuration declares.
5. As a client developer, I want a target to be a JSON object with separate
   `media`, `id` and `steps` fields, so that each field says what it is and no
   field carries another field's meaning.
6. As a client developer, I want the same target shape in `POST /api/x`, in
   `POST /api/view` and in a View response, so that one client type covers both
   directions.
7. As a client developer, I want an id that does not exist to be a `404`, and a
   locator or step that is invalid against the schema to be a `400`, so that a
   missing entity and a wrong locator are told apart.
8. As a client developer, I want an empty target list to mean "nothing", so that
   a request that resolves to nothing is a no-op rather than an error.
9. As a client developer, I want a target without `steps` to select whole
   entities, and a target with `steps` to select a value inside them, so that
   entity selection and value selection are one object with no length rule.
10. As a config author, I want a Logic unit to declare what it reads as a
    locator with no id, so that the shape cannot express "this unit applies to
    one **Entity**".
11. As a config author, I want the loader to reject an id in a configuration
    declaration, so that the mistake is caught at load instead of shipping.
12. As a config author, I want a declaration's first segment to be the **Media
    type**, so that one locator names one scope and one value chain.
13. As a config author, I want the steps of a locator to be validated against
    the schema, so that a wrong tag or **Node** name fails the load.
14. As a Daemon maintainer, I want the resolver to expand a target into concrete
    targets from the in-memory index, so that it never reads a **Lock** from
    disk.
15. As a Daemon maintainer, I want the **Media type** to come from the target's
    `media` field, so that the resolver never searches **Media types** for an
    id.
16. As a Daemon maintainer, I want locator parsing and schema validation to be
    one function shared by the wire, the CLI and configuration, so that the
    three cannot drift.
17. As a Daemon maintainer, I want index steps to stay 1-based while the step
    list is a 0-based vector, documented once, so that no layer converts between
    them.
18. As a Daemon maintainer, I want an index of `0` or above `2^53 - 1` rejected,
    so that a Lua number and a Rust `usize` read the same step the same way.
19. As a Daemon maintainer, I want schema errors and absent data to be separate:
    a bad locator is a `400`, while a locator that finds nothing in one entity
    gives that target a `nil` value, so that a bulk target is not broken by one
    sparse **Entity**.
20. As an action author, I want a bulk target to reach `run(ctx)` as a set of
    concrete targets, so that I never see a wildcard in `ctx`.
21. As an action author, I want `ctx` to carry the structured `media`, `id`,
    `steps`, `lock` and `value`, so that I can act on the value and read the
    target exactly as the caller sent it.
22. As a web app user, I want a button that acts on every album to send one
    target instead of a list of ids, so that the request does not grow with the
    library.
23. As a reader of this repository, I want one document that defines a target
    and a locator, so that the action, Logic and View specs can reference it
    instead of each describing them differently.

## Implementation Decisions

### 1. The locator type

```
Locator = string | Step[]
Step = Key(string) | Index(usize)      // index is 1-based
```

- A locator is a non-empty chain of steps: a dotted string of keys and numeric
  segments, or a list of the same steps. The step list is the canonical data
  shape; the string is its text spelling.
- Every key step is non-empty.
- Every index step is at least `1` and at most `2^53 - 1`, the largest whole
  number a Lua number holds exactly.
- A locator has no media-type requirement. `d.get(table, locator)` reads any
  table with one.
- `d.get(table, nil)` and an empty step list still return the table itself, as
  they do today; that is the reader's "no path" case, not a locator.

The step list is a Rust vector, so its first element is index `0`. The *indexes*
inside it are 1-based. The documentation states both once, and no layer converts
between them.

### 2. The target shape

```
Target = { media: string, id?: string, steps?: Step[] }
```

- `media` is required, non-empty, and a declared **Media type**.
- `id` is optional. Present, it is a non-empty string and narrows the set to one
  **Entity**. Absent means every **Entity** of that **Media type**. `null` is
  rejected, so absence has one spelling.
- `steps` is optional. Present, it is a non-empty list of steps inside the
  entity. Absent means the whole entity. An empty `steps` list is rejected, so
  an entity target has one spelling.
- A field the object does not declare is an error, so a typo fails by name
  instead of shifting a position.
- No `path` key exists on a target.

The two optional fields give four cases, named by presence:

| `id` | `steps` | Name | Selects |
| --- | --- | --- | --- |
| absent | absent | wildcard entity target | every entity of the media type, whole entity |
| present | absent | concrete entity target | one entity, whole entity |
| absent | present | wildcard value target | the value at steps in every entity of the media type |
| present | present | concrete value target | the value at steps in one entity |

- **entity target** — no `steps`. **value target** — has `steps`.
- **wildcard target** — no `id`. **concrete target** — has `id`.

A View accepts only entity targets. An action accepts any target. Resolution
expands a wildcard target into concrete targets, so no wildcard reaches a hook.

### 3. Selection, validation and resolution

Selection is one rule, used by every caller:

- `media` and `id` select the entity set. `steps` never filters the entity set.
- `steps` selects the value inside each selected entity.
- A step that does not land on an entity gives `value = nil` for that entity. It
  is data absence, not a `400`, and the entity still produces a target.
- A wildcard target expands in identity order: **Media type**, then id, with
  natural string compare for both parts. This is the same order a View uses by
  default.

Validation is separate from data absence:

- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- A malformed step (empty key, index of `0`, index above the limit, leading
  zero) is `400`.
- A step that does not resolve against the schema of the **Media type**
  (unknown section, undeclared tag, object, image or node, stepping into a
  leaf) is `400` before any entity is read. The schema sections are `id`,
  `location`, `tags`, `objects`, `images`, and `nodes`, and the media schema
  exposes the declared **Tag**, **Object** and **Image** names.
- An **Object** is an arbitrary Lua table, so its inner keys are not in the
  schema. A typo below a declared **Object** finds nothing and gives `nil` for
  each entity.
- With an `id`, that **Entity** must be indexed, else `404`.

| Target | Set |
| --- | --- |
| `{ media = "album" }` | every album, whole entity |
| `{ media = "album", id = "Artist - Album" }` | one album, whole entity |
| `{ media = "album", steps = ["tags", "genre"] }` | the genre of every album, or `nil` |
| `{ media = "album", steps = ["nodes", "track", 1] }` | the first track of every album, or `nil` |

### 4. Target identity

- A target's identity is `(media, id, steps)`, where an absent optional field is
  a distinct value from any present one.
- A lock's identity stays `(media, id)`. One lock is held once per entity even
  when several targets name different values in it.
- Expanded targets are deduplicated by full target identity in first-reference
  order. Two value targets on one album with different steps are both kept. A
  wildcard entity target and a concrete entity target on one album collapse to
  one entry. An entity target and a value target on the same album both survive
  because `steps` differs.

### 5. The wire

A target is a JSON object:

```json
{ "media": "album" }
{ "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" }
{ "media": "album", "steps": ["tags", "genre"] }
{ "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb", "steps": ["nodes", "track", 1] }
```

A request carries a list of targets. An empty list is a valid empty set: nothing
is selected, and an action still runs once with `ctx.targets = {}`. That lets a
targetless action do a fixed job.

An array form, `[media, id, steps]`, was considered and dropped. Positions make
"no id" a length the reader has to know, and the object maps one-to-one onto the
target a hook context carries.

### 6. The CLI

`-t LOCATOR [ID]`, repeatable and interleavable:

```
datamile x add_tag -t album
datamile x add_tag -t album 'AFX - 2005 - Hangable Auto Bulb'
datamile x add_tag -t album.tags.genre
datamile x add_tag -t album.nodes.track.1 'AFX - 2005 - Hangable Auto Bulb'
```

- One value is a lock-rooted locator; two values are a locator and an id. A
  locator that names only the Media type has no steps, so it sends an entity
  target.
- The CLI calls the pure `expand_locator` on the locator: the first step becomes
  `media`, the rest becomes `steps`. It does not load the config and does not
  know which media types exist. It sends `media`, `steps`, and the optional `id`
  as the wire object.
- A locator with invalid syntax fails in the CLI before the request. An unknown
  media type or schema-invalid steps comes back as a server `400`.
- `-t album film` therefore means locator `album`, id `film`. Two targets are
  two `-t` flags, and the help text says so.
- A bare id is not expressible anywhere, because every target names its
  **Media type** first. That is the point: the resolver never searches.
- `-l FILE [LOCATOR]` reads a lock file, takes the **Media type** from the
  envelope and the id from the lock, and takes the optional lock-rooted locator
  for `steps`. A locator that names only the Media type gives an entity target.
  A locator whose Media type differs from the lock envelope fails in the CLI.

### 7. Configuration carries lock-rooted locators, never ids

A Logic unit declares `reads`: a lock-rooted locator string, or a list of them.
The loader calls the pure `expand_locator` on each locator to derive its
**Media type** and steps, then validates the media type and steps against the
schema at load. A read has no id field; every segment is a step. Each distinct
read string becomes one Lua bytecode chunk per **Entity** in the **Entity
index**; `specs/logic-model` owns the `reads` field, that cache and the
evaluation contract. This document owns the locator syntax and expansion.

### 8. What this changes

The code carries a target as the 2-tuple `[id, path]`, rejects an empty id,
orders the CLI flag as `-t <ID> <PATH>`, and sends a target over the wire as that
tuple. This document changes all four points: a three-key object on the wire,
`media` first, optional `id` and `steps`, and `-t LOCATOR [ID]`.

Everything else in the action contract stands: one `run(ctx)` per request with
every resolved target in `ctx.targets` in first-reference order, resolution from
the in-memory index, the always-present full-lock bytecode chunk, deduplicated
`ActionTargets`, the `-l` rules and the `cwd` fallback. See `specs/actions`.

## Testing Decisions

- **What makes a good test:** a real request or a real command, asserting what a
  caller sees: the resolved set, the status code, the error text. A test never
  inspects how the target is stored internally.
- **Seam 1, the types.** Unit tests cover locator parsing and the target shape:
  a missing media type, an empty media type, `"id": null`, an empty id, an
  empty `steps` list, an empty key, an index of `0`, an index above the limit,
  and a leading zero. They also cover `expand_locator` on a lock-rooted locator,
  including a media type the server does not declare (the split still succeeds),
  and the round-trip of a target with and without `id` and `steps`.
- **Seam 2, the CLI.** The existing `x_cli` end-to-end tests cover `-t LOCATOR`,
  `-t LOCATOR ID`, repeated `-t`, a malformed locator failing locally, a locator
  with an unknown **Media type** returning a server `400`, and the `-l` form.
  They assert the resolved ids, not the flag parsing.
- **Seam 3, the Daemon.** `TestServer` tests cover a bulk target expanding to
  every **Entity**, a missing id returning `404`, a schema-invalid steps list
  returning `400`, a sparse entity returning `value = nil`, deduplication by
  `(media, id, steps)`, and an empty target list doing nothing.
- **Seam 4, configuration.** `MediaVm` load tests cover a Logic unit's `reads`
  locator and an extra segment that does not resolve against the schema.
- **No new seams.** Three of the four already exist, and the fourth is the
  config load seam the Logic spec already uses.
- **Prior art:** `crates/datamile-lock/src/path.rs` tests, `x_cli`,
  `crates/datamile-tests`, and `crates/datamile-domain/src/lua_tests.rs`.

## Out of Scope

- How many targets one action call receives. A bulk target can expand to
  hundreds of **Entities**, and the action contract is still one `ctx` with
  every target in it. That decision belongs to the action spec.
- Wildcards. A target names one exact locator; "every element of a list" is
  expressed by naming the list itself.
- `EntityKey`, which stays the `(Media type, dir)` pair used by discovery, state
  and the watcher. A target is not an entity key.
- The query and view API in the `view-api` spec.

## Further Notes

- **Locator is generic; lock-rooted is a usage.** `d.get` reads any table with a
  locator. `expand_locator` is pure and knows no media types. Only the server
  and the config loader check `media` and `steps` against the schema.
- **Two 1-based rules, one document.** Step *indexes* are 1-based because Lua
  and the wire both read them that way. The *step list* is a vector and starts at
  `0`. The old spelling `path[1]` for the media type is gone; there is no `path`.
- **Both optional keys are presence-typed.** `id` absent is a wildcard, present
  is one entity. `steps` absent is an entity, present is a value. Neither key
  has a `null` form.
- **Bulk targets change the scale of an action.** `-t album` over 953 albums
  resolves 953 concrete targets, and the action contract hands all of them to one
  `run(ctx)`. The cost is one lock per **Entity**, in memory for the Daemon and
  on the wire for the CLI, with no hidden batching and no hidden cap.
