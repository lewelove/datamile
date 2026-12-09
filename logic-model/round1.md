# Round 1: the View, its predicates, its formatters

Decisions taken while grilling the collision between the old `specs/logic` and
the new Logic model. This is a record of what was decided, not a spec.

## What a View is

A **View** is the result of colliding three things:

1. **Targets**: the candidates. All of them when the request omits targets.
2. **Logic predicates**: `filter` by name, or `grouper` plus `key` for a pinned
   bucket.
3. **An Order**: the order the result is walked in.

It returns the resulting **Targets** in that order, plus the value of every
requested **Formatter**, each computed over that same result.

A View does not group. Bucket counts for a sidebar stay on the group endpoint,
because a flat list cannot carry counts and a Formatter returns a scalar, not a
map.

## The request

```json
{
  "targets": [ { "path": ["album"], "id": "AFX - 2005 - Hangable Auto Bulb" } ],
  "predicates": [
    { "filter": "noise" },
    { "grouper": "genre", "key": "Noise" }
  ],
  "order": "year",
  "formatters": ["total_duration"]
}
```

- `targets` omitted means every **Entity**. Present, it restricts the
  candidates.
- `predicates` are one uniform shape: an object with `filter`, or an object with
  `grouper` and `key`. No string shorthand.
- `predicates` combine with **AND only**.
- `order` omitted means the default order.

## The response

```json
{
  "targets": [ { "path": ["album"], "id": "Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11" } ],
  "formatters": { "total_duration": 2089757 }
}
```

- `targets` is the ordered result, in the same shape a request accepts, so a
  View result chains straight into `/api/x` and back into `/api/view`.
- A returned target is entity-level: its `path` is the one-element media type.
- `formatters` carries one entry per requested Formatter. It is empty when none
  was requested.

## The default order and the default filter

A View always has an order and always has a filter, even when the request omits
both.

- The **default order** is the identity order: media type, then id. It is what a
  Lua `sort` returning `{}` produces, because the engine appends the identity to
  every sort key.
- The **default filter** is always `true`, so it selects every candidate.

Both defaults are named `default`, and a configuration may declare a **Filter**
named `default` and an **Order** named `default` to replace what those names
mean. A request that omits the field gets the configured `default`.

## Formatters

A **Formatter** is a named Lua hook shaped exactly like an **Action**, with one
difference: it returns a value instead of doing something.

- It receives the same context an Action receives: `{ targets, options, isatty }`,
  with `path` at the entity level, so `value` is the entity and `lock` is the
  envelope.
- The targets arrive in the View's final order.
- It returns a **scalar only**: a string, a number or a boolean. `nil` is
  allowed.
- Anything else is an error. The failure is logged and reported on the wire.
- The daemon runs it, because the web app has no Lua.
- A View may request several Formatters; each runs over the same result.

## What is dropped

- **Library** and **Cabinet** leave the configuration. A saved query becomes a
  client product.
- The old **Formatter** meaning — a per-group Lua projection returning arbitrary
  JSON — is gone. The word now means one scalar over a target set.
- The old grouped View response, `{ groups: [...] }`, is gone from `/api/view`.

## What is left open

- **Shelves.** They may stay, but how a request calls one is undecided. A
  namespaced reference such as `shelf_name:filter` was suggested and is not
  settled.
- **The target wire shape.** This record writes a target as
  `{ "path": [...], "id": "..." }`. `specs/target-definition` currently writes it
  as an array, `[path]` or `[path, id]`. One shape has to win.
- **Predicate scope across media types.** A Filter declared for albums only,
  used in a View that spans albums and films.
- **Formatter options.** Whether the View request carries `options` for the
  Formatters, since an Action context has them and a View request has none.
- **A failing Formatter among several.** Whether one failure fails the whole
  request or the others still return.
- **The cost of a Formatter over a large set.** Every target brings its lock,
  so a Formatter over the whole library holds the whole library.
