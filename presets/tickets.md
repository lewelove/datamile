# Tickets: presets

Flow for `specs/api-view` and `specs/presets` together:

1. `specs/api-view` #1: `POST /api/view` returns rows from a set and a sequence. No blockers.
2. `specs/api-view` #2: `branches` returns each row's tree. Blocked by api-view #1.
3. `specs/api-view` #3: `groupers` returns group positions and chains. Blocked by api-view #1.
4. `specs/presets` #1: Preset declaration, validation, and the `presets` wire. No blockers.
5. `specs/api-view` #4: the web app queries one screen through `POST /api/view` with Presets. Blocked by api-view #1, #2, #3 and presets #1.
6. `specs/presets` #2: the web app navigates Presets and drops the Library, Shelf, and Cabinet views. Blocked by presets #1 and api-view #4.
7. `specs/logic-model` #7: remove the `manifest` wire key and Library, Shelf, and Cabinet. Blocked by api-view #4 and presets #2.

Verification is batched. Run the scoped test command once per ticket. Run `devenv shell -- lint` and `devenv shell -- tests` once after ticket 7, not per ticket. Do not run `devenv shell -- build` during this flow.

Every ticket follows `CODING_STANDARDS.md` and the values in `AGENTS.md`: one canonical owner, typed boundary parsing, no `get_*` names, no silent fallbacks, and delete with the replacement.

## #1: [x] Preset declaration, validation, and the `presets` wire

Scope: Configuration declares a Preset with
`datamile.preset({ role, name }, definition)`. The definition carries only
`label`, `set`, `sequence`, `filters`, `orders`, `groupers`, and `presets`. An
unknown field or a `media` field fails the load. `role` and `name` are
non-empty `[a-z0-9_]+` strings with at least one non-digit, and a duplicate
`(role, name)` fails the load. An omitted `set` defaults to `true`. An omitted
`sequence` defaults to `{ "reverse": false }`. Every name in `filters`,
`orders`, `groupers`, and `presets` must exist in its kind, and duplicates
inside a list fail the load. The Preset graph is acyclic. `set` and `sequence`
are validated as data with the existing set and sequence validators. Every
error names the Preset and the field. The logic layer owns one generic Preset
registry and validates it; it never interprets `role` and never evaluates a
Preset. `INIT` and `LOGIC_UPDATE` carry a top-level `presets` map beside
`logic`, nested by role then name. `LOGIC_UPDATE` replaces the map. A Preset is
emitted after defaults and validation: `set` and `sequence` are always
present, an absent `label` has no key, references stay `[role, name]`, child
Presets are not inlined, and option list order is preserved.

Blocked by: None (can start immediately)

Spec: `specs/presets/spec.md` sections 1 to 6 and Testing Decisions seams 1 and 2; `specs/logic-model/spec.md` sections 8, 9, 11, and 13.

TDD tests (config load in `datamile-domain`, wire in `datamile-tests`):
- a valid query Preset loads and defaults `set` to `true` and `sequence` to `{ "reverse": false }`
- a valid container Preset loads with child references
- ordered option lists keep their declared order on the wire
- duplicate `(role, name)` fails the load
- a malformed role, a malformed name, an all-digit name, and an empty name fail the load
- `sequence` without `set` gets `set = true`, and `set` without `sequence` gets the default sequence
- a duplicate name in `filters`, `orders`, `groupers`, or `presets` fails the load
- an unknown Filter, Order, Grouper, or child Preset fails the load and names the Preset and field
- a direct cycle and an indirect cycle fail the load
- an unknown definition field and a `media` field fail the load
- a `set` with an unknown leaf name fails the load, and a `sequence: {}` or unknown Order fails the load
- `INIT` carries top-level `presets` beside `logic`, nested by role then name
- references stay two-element arrays and child Presets are not inlined
- `set` and `sequence` are always present, and an omitted `label` has no key
- `LOGIC_UPDATE` replaces the Preset map

Acceptance criteria:
- [x] configuration declares Presets with one call, and the domain knows only the generic Preset
- [x] reference, duplicate, cycle, field, and set/sequence validation runs at configuration load and names the failing Preset and field
- [x] `INIT` and `LOGIC_UPDATE` carry the nested `presets` map beside `logic`, and `LOGIC_UPDATE` replaces it
- [x] Presets are validated as data and never evaluated

Checks: `devenv shell -- cargo test -p datamile-domain -p datamile-logic -p datamile-tests` once.

## #2: [x] The web app navigates Presets and drops the Library, Shelf, and Cabinet views

Scope: The web app reads `presets` and `logic` from `INIT` and `LOGIC_UPDATE`
and reads no `manifest`. It renders a container Preset from its child
references in declared order, and a query Preset from its label. Filter,
order, and grouper menus follow the Preset's ordered option lists. Selecting a
query Preset sends its `set` and `sequence` to `POST /api/view` through the
query path from `specs/api-view` #4. The Library, Shelf, and Cabinet views and
their navigation are removed. A `LOGIC_UPDATE` replaces the Preset map and
updates the rendered Presets.

Blocked by: `specs/presets` #1 and `specs/api-view` #4

Spec: `specs/presets/spec.md` sections 5, 6, and 7.

TDD tests (bun tests in `interfaces/web-app`):
- the client reads `presets` and `logic` from `INIT` and replaces them on `LOGIC_UPDATE`
- a container Preset renders its child references in declared order
- a query Preset renders with its label and sends its `set` and `sequence` to `POST /api/view`
- filter, order, and grouper menus follow the Preset's ordered option lists
- the client reads no `manifest` and the Library, Shelf, and Cabinet views and navigation are gone

Acceptance criteria:
- [x] the client reads only `presets` and `logic`, and no `manifest` read remains
- [x] container Presets render their children, query Presets drive `POST /api/view`, and menus keep the declared option order
- [x] the Library, Shelf, and Cabinet client views and navigation are gone
- [x] the bun tests pass

Checks: `bun run test` in `interfaces/web-app` once.
