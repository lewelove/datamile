# The View decisions

Every decision taken while grilling the collision between the old `specs/logic`
and the new Logic model. This record covers both rounds; nothing here is still
open unless it says so.

## 1. The target, on every surface

One rule, three spellings, each natural to its surface.

| Surface | Shape | Why |
| --- | --- | --- |
| Configuration | `targets = "album.tags.genre"` | Lua wants brevity, and a declaration never carries an id |
| CLI | `-t PATH [ID]` | A shell wants position, and two values are obvious |
| Wire | `{ "path": ["album"], "id": "…" }` | JSON wants names, and the id is optional |

The wire is an object everywhere: `/api/x`, `/api/view`, and the targets a View
returns. `path` is required. `id` is optional, and absent or `null` both mean
every **Entity** of the media type. An undeclared field is an error.

The array form `[path]` / `[path, id]` was dropped: "no id" becomes a length the
reader must know, `[["album"]]` and `["album"]` are easy to confuse, and the
object maps one-to-one onto the target a hook context carries.

## 2. Dedupe and glob

- **An absent id means every Entity of that Media type.** `{ "path": ["album"] }`
  is all albums.
- **Targets are deduplicated by `(Media type, id)` in first-reference order.**
  `[album, album+"ID", film]` resolves to every album and every film; the
  specific album adds nothing because the glob already covers it.
- **This applies to both endpoints.** `/api/x` dedupes as well, so one request
  cannot run an action twice on one target. Running twice means two requests, or
  a loop inside the action.

## 3. What a View is

A **View** collides three things:

1. **Targets**: the candidates. All of them when the request omits targets.
2. **Logic predicates**: `filter` by name, or `grouper` plus `key` for a pinned
   bucket.
3. **An Order**: the order the result is walked in.

It returns the resulting **Targets** in that order, plus the value of every
requested **Formatter**, each computed over that same result.

A View does not group. Bucket counts for a sidebar stay on the group endpoint,
because a flat list cannot carry counts and a Formatter returns a scalar.

## 4. The request

```json
{
  "targets": [ { "path": ["album"], "id": "AFX - 2005 - Hangable Auto Bulb" } ],
  "predicates": [
    { "filter": "noise" },
    { "grouper": "genre", "key": "Noise" }
  ],
  "order": "year",
  "formatters": ["total_duration"],
  "options": ["ms"]
}
```

- `targets` omitted means every **Entity**. Present, it restricts the
  candidates, and every target is entity-level: a path deeper than the media
  type is a `400`.
- `predicates` are one uniform shape, an object with `filter`, or an object with
  `grouper` and `key`. No string shorthand. They combine with **AND only**.
- `order` omitted means the `default` order.
- `formatters` names zero or more Formatters.
- `options` is optional and reaches every Formatter.

## 5. The response

```json
{
  "targets": [ { "path": ["album"], "id": "Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11" } ],
  "formatters": { "total_duration": 2089757 }
}
```

- `targets` is the ordered result, in the shape a request accepts, so a View
  result chains into `/api/x` and back into `/api/view`.
- `formatters` carries one entry per requested Formatter, `null` when that
  Formatter returned `nil`. It is empty when none was requested.

## 6. The default order and the default filter

A View always has an order and always has a filter.

- The **default order** is the identity order: media type, then id. It is what a
  Lua `sort` returning `{}` produces, because the engine appends the identity to
  every sort key.
- The **default filter** is always `true`, so it selects every candidate.

Both names always resolve. A configuration may declare a **Filter** named
`default` and an **Order** named `default` to replace what those names mean, and
the declared one is listed in the manifest like any other. A declared `default`
must cover every declared **Media type**, or the load fails, because a `default`
scoped to albums would break every cross-media View.

## 7. Predicate scope

A predicate narrows every **Media type** in scope. A **Media type** the predicate
does not cover contributes no entities, because the predicate is a bitmap and the
intersection is mechanical. There is no scope check and no `400`: a View with an
album-only Filter over albums and films returns albums only.

## 8. Formatters

A **Formatter** is a named Lua hook shaped exactly like an **Action**, with one
difference: it returns a value instead of doing something.

- It receives the same context an Action receives, `{ targets, options, isatty }`,
  with `path` at the entity level, so `value` is the entity and `lock` the
  envelope. `isatty` is always false for a Formatter.
- The targets arrive in the View's final order.
- It returns a **scalar only**: a string, a number or a boolean. `nil` is
  allowed and becomes `null` in the response.
- Anything else, or a raised error, fails the whole request with `500` naming the
  Formatter. It is logged as well.
- The daemon runs it, because the web app has no Lua. The CLI asks the daemon for
  the value rather than running Formatters locally.
- A Formatter declares no targets. Its input is the View's result.
- A View may request several Formatters; each runs over the same result, and the
  locks are converted once for all of them.
- A Formatter over a large set holds the whole set. That is the price of the set,
  the same price a bulk Action already pays, and there is no cap.

## 9. What is dropped

- **Library** and **Cabinet** leave the configuration. A saved query becomes a
  client product.
- **Shelf** leaves too. A Shelf was already a Filter and an Order, and a client
  preset pairs them, so `shelf_name:filter` has nothing left to name.
- The old **Formatter** meaning, a per-group Lua projection returning arbitrary
  JSON, is gone. The word now means one scalar over a target set.
- The old grouped View response, `{ groups: [...] }`, is gone from `/api/view`.

## 10. What is still open

- **The group endpoint.** The sidebar needs bucket counts under the same
  predicates a View used. Today the group request takes a library and one filter,
  which cannot match an arbitrary predicate list, so the group request needs the
  same `targets` and `predicates` fields as a View. Its exact shape is the next
  thing to settle.
- **The glossary.** **Formatter** and **Predicate** need entries, **Target** must
  change from `[id, path]` to `{ path, id? }`, **View** must change from "ordered
  Entity ids from a Library" to "ordered Targets from candidates, predicates and
  an Order", and **Action** must sharpen "targetlessly" to "with an empty target
  set".
