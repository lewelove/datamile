# Presets: named containers over Logic Units

## Problem Statement

A client needs higher-order composition. It wants to show a shelf, a library, a
cabinet, a sidebar, or a room. The domain owns only Filters, Groupers, Orders,
media types, and entities. Those higher-order words belong to user
configuration and the client.

A flat name string cannot carry ordered lists of allowed Filters, Orders, and
Groupers, a child reference list, or validation of each reference kind. A full
type system adds schema definitions, a schema interpreter in the client, and a
second language for field shapes. The client already decides how to render a
media type. It can decide how to render a Preset role.

The client needs ready-made data on `INIT` and `LOGIC_UPDATE`. It reads a
Preset by name and sends its query fields to `/api/view`.

## Solution

One generic concept: the **Preset**. A Preset is a named container record with a
two-string identity, `(role, name)`. The `role` is a free-form string the client
uses to pick a renderer. The domain carries it as data.

A Preset can carry:

- a `set` and `sequence`, defaulted when omitted;
- ordered option lists of Filter, Grouper, and Order names;
- references to child Presets;
- a display label.

The `datamile-logic` layer validates references, expression syntax, duplicates,
and cycles at configuration evaluation time. The server emits Presets as data in
`INIT` and `LOGIC_UPDATE`.

The config declares the query fields. The logic layer applies the defaults and
validates them. The server emits them. The client picks a Preset, sends its
`set` and `sequence` to `/api/view`, and walks container Presets for layout.

The logic layer gains one generic Preset registry. Shelf, library, cabinet,
sidebar, and room stay user and client concepts.

## User Stories

1. As a config author, I want to name a composition with a role and a name, so
   that a shelf named `main` and a cabinet named `main` have separate
   identities.
2. As a config author, I want a Preset to reference existing Filters, Groupers,
   and Orders by name, so that I reuse Logic Unit definitions.
3. As a config author, I want a Preset to carry a ready-made set and sequence,
   with defaults when omitted, so that the client receives a complete View
   query.
4. As a config author, I want a Preset with `presets` children to act as a
   container, so that a cabinet can list shelves without defining a query.
5. As a config author, I want a Preset to carry ordered option lists, so that a
   library menu keeps the order I wrote.
6. As a config author, I want a Preset to reference child Presets, so that a
   room can list cabinets and a cabinet can list shelves.
7. As a config author, I want an unknown primitive or Preset reference to fail
   the configuration load, so that a typo never reaches the client.
8. As a config author, I want a cycle between Presets to fail the load, so that
   the client never walks forever.
9. As a config author, I want an omitted `set` and `sequence` to take their
   defaults, so that a shelf needs no boilerplate for the common case.
10. As a config author, I want a duplicate `(role, name)` to fail the load, so
    that one Preset cannot silently replace another.
11. As a config author, I want the role and name to follow the action naming
    rule, so that every configured identifier has one shape.
12. As a config author, I want to declare a Preset with one call that matches
    the `INIT` path, so that the config and the wire use the same two keys.
13. As a config author, I want a helper function in my own configuration to add
    a role for me, so that I can write short shelf and cabinet calls.
14. As a client developer, I want `INIT` to carry all Presets in one nested map,
    so that I resolve a reference with two lookups.
15. As a client developer, I want a Preset reference to be a two-element array
    `[role, name]`, so that one identity shape works in config and on the wire.
16. As a client developer, I want every Preset to carry `set` and `sequence`,
    so that I send them to `/api/view` directly.
17. As a client developer, I want a container Preset to carry child references,
    so that I know to render its children.
18. As a client developer, I want the option lists on a Preset, so that I build
    filter, order, and grouper menus in the configured order.
19. As a client developer, I want `LOGIC_UPDATE` to replace the Preset map, so
    that a reload never leaves stale Presets in my UI.
20. As a Daemon maintainer, I want the logic layer to validate Presets without
    evaluating them, so that a Preset costs nothing during a View.
21. As a Daemon maintainer, I want Presets to carry no media field, so that one
    universe and one set language stay the only selection model.
22. As a Daemon maintainer, I want the domain to know only a generic Preset, so
    that new compositions need no domain code.
23. As a Daemon maintainer, I want the server to emit Presets as declared, so
    that the client and config see the same data.

## Implementation Decisions

### 1. Declaration

Configuration declares a Preset with one function:

```lua
datamile.preset({ role, name }, definition)
```

The first argument is the identity array. It has exactly two strings. Both
`role` and `name` match `[a-z0-9_]+` and contain at least one non-digit. The
identity is compared by content. A duplicate `(role, name)` fails the
configuration load.

The declaration keeps the two-argument pattern of the other Logic Unit
declarations: identity first, definition second. The definition table carries
the fields below. Role is the first element of the identity array.

### 2. Definition fields

A Preset definition carries these fields. Unknown fields fail the load.

- `label`: optional non-empty string. If omitted, the wire omits the `label`
  key.
- `set`: optional set expression. It defaults to `true`. Grammar belongs to
  `specs/logic-model`.
- `sequence`: optional sequence primitive. It defaults to `{ "reverse": false }`.
  Grammar belongs to `specs/logic-model`.
- `filters`: optional ordered list of Filter names.
- `orders`: optional ordered list of Order names.
- `groupers`: optional ordered list of Grouper names.
- `presets`: optional ordered list of Preset references.

Omitted `set` defaults to `true`. Omitted `sequence` defaults to
`{ "reverse": false }`. Omitted and explicit default are the same. A Preset with
`presets` children is a container. A Preset with no children is a query Preset.
A Preset can carry both.

The definition carries these fields only. There is no `media` field. The
universe is one space across all media types. A Preset that needs one media
type writes a media leaf in its `set`.

Option lists are data for the client. The query is the defaulted `set` and
`sequence`.

### 3. References

A Preset reference is a two-element array `[role, name]`. It is the same shape
as the declaration identity.

Every name in `filters`, `orders`, and `groupers` must exist in its kind. Every
reference in `presets` must name an existing Preset. A missing name fails the
configuration load and names the Preset and the field. Duplicate names inside
`filters`, `orders`, `groupers`, or `presets` fail configuration evaluation.

The Preset graph is acyclic. A direct or indirect cycle fails the configuration
load.

### 4. Validation and emission

The server creates Logic Units from their own declarations. The config declares
Filters, Groupers, and Orders. The Preset references them.

The `datamile-logic` layer unwraps the definition, applies the defaults,
validates `set` and `sequence` as data (grammar, leaf names, and references),
and emits the defaulted values on the wire. The client composes container
Presets and reads each child Preset's `set` and `sequence`.

A Preset reference stays a child reference. A Preset is not a set leaf and not a
sequence leaf. The client builds any combined query from the child Presets it
chooses.

### 5. Identity and storage

Preset identity is `(role, name)`. The wire stores Presets as a nested map:

```json
{
  "presets": {
    "shelf": {
      "ambient50": {
        "label": "Ambient 50",
        "set": { "order": "ambient50_position" },
        "sequence": { "order": "ambient50_position" }
      }
    }
  }
}
```

A reference `[role, name]` resolves as `presets[role][name]`.

The declaration path and the `INIT` path use the same two keys in the same
order. The Lua call is one plain function.

### 6. Wire

`INIT` and `LOGIC_UPDATE` carry the full Preset map in a top-level `presets`
object beside `logic`. `LOGIC_UPDATE` replaces the map, so a reload never leaves
stale Presets in a client.

A Preset is emitted after defaults and validation. `set` and `sequence` are
always present on the wire. An omitted `label` has no `label` key on the wire.
References stay as two-element arrays. Child Presets are not inlined. One Preset
can be referenced by several parents without duplication.

Ordered lists keep their declared order. The server preserves the list order.

### 7. Client use

The client reads `presets[role][name]` from configuration data. The old Library,
Shelf, and Cabinet client views are removed.

- Every Preset carries a complete query. The client can send any Preset's `set`
  and `sequence` to `/api/view` with the requested `groupers` and `branches`.
- A Preset with `presets` children renders them.
- The client builds menus from `filters`, `orders`, and `groupers` in list order.

The client reads the ready-made `set` and `sequence` values from the Preset.

### 8. Domain boundary

The `datamile-logic` layer owns one generic Preset registry and its pure
validation. It validates references, kinds, duplicates, cycles, and the set and
sequence fields at configuration evaluation time. It carries the result in the
Presets wire data.

The logic layer does not interpret `role`. It does not evaluate a Preset. The
words shelf, library, cabinet, sidebar, and room stay in user configuration and
client code.

### 9. Cost

Validation runs once at configuration evaluation time and walks each Preset
field once. The Preset layer adds no work during a View. A View receives the
same `set` and `sequence` values it would receive from a hand-written request.

## Testing Decisions

- **What makes a good test:** a real configuration loaded through the supported
  path, asserting the exact validation error or the exact Preset data on the
  wire. A test never inspects a registry or an internal map shape.

- **Seam 1, configuration load.** The existing `MediaVm::evaluate_config` tests
  cover: a valid query Preset, a valid container Preset, ordered option lists,
  child references, duplicate `(role, name)`, a malformed role, a malformed name,
  an all-digit name, an empty name, omitted `set` defaulting to `true`, omitted
  `sequence` defaulting to `{ "reverse": false }`, `sequence` without `set`
  getting `set = true`, `set` without `sequence` getting the default sequence, a
  duplicate name in an option list or child list, an unknown Filter, an unknown
  Order, an unknown Grouper, an unknown child Preset, a direct cycle, an
  indirect cycle, an unknown definition field, and a `media` field rejected.

- **Seam 2, the wire.** The existing `INIT` and `LOGIC_UPDATE` tests cover:
  Presets in the nested map, top-level `presets` beside `logic`, references as
  two-element arrays, `set` and `sequence` always present, omitted labels
  absent, child Presets not inlined, list order preserved, and a reload
  replacing the Preset map.

- **Seam 3, end-to-end Daemon path.** One `TestServer` test loads a config with
  one shelf Preset, reads it from `INIT`, sends its `set` and `sequence` to
  `/api/view`, and asserts the returned rows. This is the highest seam and the
  slowest, so it carries one scenario.

- **No new seams.** All three exist.

- **Prior art:** `crates/datamile-domain/src/lua_tests.rs`, the INIT and
  LOGIC_UPDATE tests in `crates/datamile-tests`, and `TestServer` in the same
  crate.

## Out of Scope

- Shelf, library, cabinet, sidebar, and room as domain concepts.
- A type system, field schemas, or schema-driven client rendering.
- Server-side Logic Unit creation from a Preset.
- Server-side derivation of `set` or `sequence` from `role`, option lists, or
  child Presets.
- Preset references as set leaves or sequence leaves.
- Per-parent overrides of a child Preset.
- Projection `branches` on a Preset. Projection belongs to the View request.
- Arbitrary client metadata beyond `label`.
- Action lists on a Preset.
- Media fields on Presets or Logic Units.
- The View set and sequence grammar, which `specs/logic-model` owns, and the
  View request shape, which `specs/api-view` owns.
- The action target contract, which `specs/api-x` owns.
- Compatibility with the old Library, Shelf, and Cabinet client views and wire
  fields.
- CLI flags and local configuration helpers.

## Further Notes

- **One identity shape.** The declaration identity and the reference are both
  `[role, name]`. JSON object keys cannot be arrays, so the `INIT` map is nested
  by role and then name. That is storage, not a second identity shape.

- **Why one plain function.** A call such as `datamile.preset.shelf(name,
  definition)` needs metatables, collides with Lua table fields, and hides the
  role in a table index. One plain function with a tuple identity is easier to
  read and to validate.

- **Role typos.** The role is free-form because the domain must not know the
  set of roles. A typo such as `shelv` creates a valid Preset with a role the
  client does not render. The naming check catches malformed strings, not
  misspellings.

- **Why no type system.** A Preset has a fixed shape and references. The client
  decides how to render each role. A schema layer would add a second language
  without adding power to the current query model.

- **User helpers.** A configuration can define `local function shelf(name,
  definition)` that calls `datamile.preset({ "shelf", name }, definition)`. The
  domain stays generic and the config stays short.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented:

- **Preset**: a named container record with identity `(role, name)` that carries
  query data, defaulted when omitted, option lists, and child Preset references.
  The logic layer validates it at configuration evaluation time and the server
  emits it. It never evaluates it.
- **Preset role**: the first part of a Preset identity. The client uses it to
  choose a renderer. The domain carries it as data.
- **Preset reference**: a two-element array `[role, name]` that names one Preset.
