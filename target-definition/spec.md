# The locator definition: steps into a table or lock

## Problem Statement

A path into a table needs one spelling across `d.get`, configuration `reads`,
and the path fields of the endpoint targets. Today the locator is mixed with one
wire target shape and its matrix, so a reader must work out which parts are
shared vocabulary and which parts belong to one endpoint.

Each endpoint also has a different target. A view selects entities, a media read
selects entities and a projection, and an action selects entities and a value
path. One shared target shape forced each endpoint to ban fields it does not
use. The shared part is the locator and the step, not the target.

## Solution

Three shared pieces and one boundary.

- A **Locator** is a chain of steps into any table or document: `tags.genre`,
  `album.tags.genre`, `nodes.track.1`. It is one string of dot-separated keys
  and 1-based indexes, or the same steps as a list. It knows nothing about
  **Media types** and nothing about locks. `d.get(table, locator)` accepts a
  locator everywhere and stays a generic table reader.
- A **Step** is a key or a 1-based index.
- A **lock-rooted locator** is a usage, not a type. It is a locator whose root
  table is a lock envelope, so its first step happens to be the **Media type**.
  `expand_locator` is the pure function that reads a lock-rooted locator and
  produces `{ media, steps }`.
- Each endpoint spec owns its target shape and matrix. `specs/view-api` owns the
  view target, `specs/media-api` owns the media target, and `specs/actions` owns
  the action target. Each target shares the selection fields `media` and
  optional `id`, then adds the field its endpoint needs.

The CLI, configuration and documentation use the locator string because a
single token is convenient there. The wire and `ctx` use structured fields.
`d.get` uses locators on any table.

## User Stories

1. As a config author, I want a locator as a dotted string or a step list, so
   that one spelling works in configuration, `d.get` and the CLI.
2. As a config author, I want a Logic unit to declare what it reads as a
   lock-rooted locator with no id, so that the shape cannot express "this unit
   applies to one **Entity**".
3. As a config author, I want the loader to reject an id in a configuration
   read, so that the mistake is caught at load instead of shipping.
4. As a config author, I want a read's first segment to be the **Media type**, so
   that one locator names one scope and one value chain.
5. As a config author, I want the steps of a locator to be validated against the
   schema, so that a wrong tag or **Node** name fails the load.
6. As a Daemon maintainer, I want locator parsing and schema validation to be
   one function shared by the wire, the CLI and configuration, so that the three
   cannot drift.
7. As a Daemon maintainer, I want index steps to stay 1-based while the step list
   is a 0-based vector, documented once, so that no layer converts between them.
8. As a Daemon maintainer, I want an index of `0` or above `2^53 - 1` rejected,
   so that a Lua number and a Rust `usize` read the same step the same way.
9. As a Daemon maintainer, I want schema errors and absent data to be separate:
   a bad path is a `400`, while a path that finds nothing gives absent or null
   data for that entity, so that a bulk target is not broken by one sparse
   **Entity**.
10. As a reader of this repository, I want one document that defines the locator
    and the step, so that the endpoint specs can reference it instead of each
    describing paths differently.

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

### 2. Lock-rooted locators

A lock-rooted locator is a locator whose first step is the **Media type**. The
rest is the chain inside the entity. `expand_locator` takes the first step as
`media` and the rest as `steps`. It checks only that the locator is
syntactically valid. It does not know which **Media types** exist, so the CLI can
call it without loading a config.

The server validates `media` against the declared types and `steps` against that
type's schema, and answers `400` when they are wrong. A read has no id field;
every segment is a step.

### 3. Schema validation

- The **Media type** must be one the configuration declares, else `400` before
  any lookup.
- A malformed step (empty key, index of `0`, index above the limit, leading
  zero) is `400`.
- A step that does not resolve against the schema of the **Media type**
  (unknown section, undeclared tag, object, image or node, stepping into a leaf)
  is `400` before any entity is read. The schema sections are `id`, `location`,
  `tags`, `objects`, `images`, and `nodes`, and the media schema exposes the
  declared **Tag**, **Object** and **Image** names.
- An **Object** is an arbitrary Lua table, so its inner keys are not in the
  schema. A typo below a declared **Object** finds nothing and gives absent or
  null data for each entity.

### 4. The empty path

An empty step list applies zero steps. It is the identity path and returns the
root table unchanged. Each endpoint decides how it spells the whole-entity path.
The action target uses an absent `steps`. The media target uses `projection:
[[]]`. `d.get(table, nil)` and `d.get(table, [])` both return the table itself.

### 5. Configuration carries lock-rooted locators, never ids

A Logic unit declares `reads`: a lock-rooted locator string, or a list of them.
The loader calls the pure `expand_locator` on each locator to derive its
**Media type** and steps, then validates the media type and steps against the
schema at load. A read has no id field; every segment is a step. Each distinct
read string becomes one Lua bytecode chunk per **Entity** in the **Entity
index**; `specs/logic-model` owns the `reads` field, that cache and the
evaluation contract. This document owns the locator syntax and expansion.

### 6. Endpoint target ownership

Each endpoint spec owns its target shape, presence matrix, validation and
response:

- `specs/view-api`: the view target `{ media, id? }`.
- `specs/media-api`: the media target `{ media, id?, projection }`.
- `specs/actions`: the action target `{ media, id?, steps? }` and the action
  context.

This spec owns the **Locator**, the **Step**, and the schema validation those
target paths use. It does not define a target shape or a target matrix.

## Testing Decisions

- **What makes a good test:** a real call, asserting what the caller sees: the
  parsed steps, the split from `expand_locator`, the status code, the error text.
  A test never inspects internal path storage.
- **Seam 1, the locator types.** Unit tests cover locator parsing: string and
  list forms, an empty key, an index of `0`, an index above the limit, and a
  leading zero. They also cover `expand_locator` on a lock-rooted locator,
  including a media type the server does not declare (the split still succeeds),
  and the empty path identity rule.
- **Seam 2, configuration.** The existing `MediaVm` load tests cover a Logic
  unit's `reads` locator and an extra segment that does not resolve against the
  schema.
- **No new seams.** Both seams exist.
- **Prior art:** `crates/datamile-lock/src/path.rs` tests and
  `crates/datamile-domain/src/lua_tests.rs`.

## Out of Scope

- The endpoint target shapes and matrices. `specs/view-api`, `specs/media-api`
  and `specs/actions` own them.
- The CLI flag mapping. `specs/actions` owns it.
- Wildcards. A locator names one exact path; "every element of a list" is
  expressed by naming the list itself.
- `EntityKey`, which stays the `(Media type, dir)` pair used by discovery, state
  and the watcher. A target is not an entity key.

## Further Notes

- **Locator is generic; lock-rooted is a usage.** `d.get` reads any table with a
  locator. `expand_locator` is pure and knows no media types. Only the server
  and the config loader check `media` and `steps` against the schema.
- **Two 1-based rules, one document.** Step *indexes* are 1-based because Lua
  and the wire both read them that way. The *step list* is a vector and starts at
  `0`. The old spelling `path[1]` for the media type is gone; there is no `path`.
- **Endpoint specs own their targets.** A view target, a media target and an
  action target share `media` and optional `id`, and each adds its own field.
  They are all called targets, and each spec documents its own wire shape.
