# Tickets: api-view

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

## #1: [ ] `POST /api/view` returns ordered rows from a set and a sequence

Scope: One new route, `POST /api/view`. The request carries `set` and
`sequence`. Unknown keys are a `400`. `set` is optional and omitted means
`true`. `sequence` is optional and omitted means the builtin identity sequence
over `(media_type, id)`. `{ "reverse": false }` means the same as an omitted
`sequence`. The query lives in `datamile-logic` and runs over the one universe
`U`: evaluate the set to one bitmap, walk the sequence, keep the uids in the
set, and map each uid to one row with `media` and `id`. The response is
`{ "targets": [ { "media", "id" }, ... ] }`. The HTTP handler parses once into
the typed `SetExpr` and `Sequence`, calls the engine, and serializes once. The
view path runs no Lua.

Blocked by: None (can start immediately)

Spec: `specs/api-view/spec.md` sections 1, 2, 4, 8, and 9; `specs/logic-model/spec.md` sections 8 and 9.

TDD tests (one TestServer suite in `datamile-tests`, plus `datamile-logic`):
- omitted `set` and omitted `sequence` return every Entity ordered by `(media_type, id)`
- a set leaf selects the right Entities, and `and`, `or`, and `not` combine them
- a sequence `{ "order": "year" }` returns rows in that Order
- `{ "reverse": false }` matches an omitted `sequence`
- `{ "reverse": true }` with no `order` reverses the builtin identity sequence
- `reverse` reverses the full sequence, including the keyless tail
- mixed Media types appear in one response
- a user Order named `default` is treated as an ordinary Order
- a known Media type with an absent id returns `200` with no rows
- `sequence: {}` is a `400`
- a malformed set is a `400` that names the field path
- an unknown Filter, Grouper, Order, Media type, or Grouper group name is a `400` that names the field
- an unknown top-level key is a `400`
- each row carries `media` and `id` and no `tree` or `groups` key

Acceptance criteria:
- [ ] `POST /api/view` answers ordered rows from `set` and `sequence` over `U`
- [ ] omitted `set` means `true`; omitted `sequence` is the builtin identity sequence; `{ "reverse": false }` matches omitted
- [ ] every unknown name, malformed set, `{}` sequence, and unknown key is a `400` that names the field
- [ ] the view path runs no Lua
- [ ] `datamile-logic` and the `datamile-tests` TestServer tests pass

Checks: `devenv shell -- cargo test -p datamile-logic -p datamile-tests` once.

## #2: [ ] `branches` returns each row's View tree

Scope: Add `branches` to the `POST /api/view` request. It is a list of
`Steps` paths that applies to every row, or a map from Media type to a list of
`Steps` paths. Each branch is entity-rooted. The server prepends the Media type
and reads the path from the full Lock. Each row gets a `tree` key. A row whose
Media type is absent from a branches map gets identity only. Branches overlay
by shared prefix, and a prefix path wins over a longer path. A missing key
stays absent. An array in the tree keeps its source length with `null` gaps at
unselected positions. A path that ends at an array returns the array unchanged.
`branches: []` returns the full Lock envelope. `branches: [[]]` returns the
whole entity object. Both skip the thinning walk. An invalid `Steps` list or an
unknown branches map key is a `400` before any Entity is read. `tree` is absent
when `branches` was omitted.

Blocked by: #1

Spec: `specs/api-view/spec.md` sections 1, 3, 4, and 8; `specs/locator/spec.md`.

TDD tests (one TestServer suite in `datamile-tests`, plus `datamile-logic`):
- `branches: []` returns the full Lock envelope for each row
- `branches: [[]]` returns the whole entity object for each row
- a branches list applies to every row
- a branches map applies per Media type, and a row of an absent Media type has no `tree`
- shared prefixes combine into one tree, and a prefix path wins over a longer path
- a branch that does not land leaves the key absent, not `null`
- a branch that ends at an array returns the array unchanged
- an array in the tree keeps its source length with `null` gaps for unselected positions
- an absent array key stays absent, and an empty source array gives an empty array
- a malformed branch `Steps` list is a `400` before any Entity is read
- an unknown branches map key is a `400`
- `tree` is absent when `branches` was omitted

Acceptance criteria:
- [ ] list and map `branches` forms both work, and `tree` appears only when `branches` was requested
- [ ] the tree rules match spec section 3
- [ ] `branches: []` and `branches: [[]]` skip the thinning walk
- [ ] invalid `Steps` lists and unknown branches map keys are `400`

Checks: `devenv shell -- cargo test -p datamile-logic -p datamile-tests` once.

## #3: [ ] `groupers` returns group positions and chained groups

Scope: Add `groupers` to the `POST /api/view` request as a list of Grouper
names. The response carries `groups` only when `groupers` was requested. A
group is `{ "group": string, "indices": [0, ...] }`. Positions are 0-based,
ascending, and index the returned `targets` array. There is no count field;
the count is `indices.length`. Empty groups are omitted. Group order is the
Grouper's `groups` order from `logic`, not the View order. An Entity appears in
every group its Grouper selected. An Entity with no group at a level is absent
from that level. Chained Groupers nest in request order, and every level's
`indices` point at the top-level `targets`. A chain cross-tabulates: an Entity
appears in the leaf for every combination of groups its Groupers selected.
Groups span Media types. An unknown Grouper name is a `400` that names the
field.

Blocked by: #1

Spec: `specs/api-view/spec.md` sections 4, 5, 6, and 8; `specs/logic-model/spec.md` section 13.

TDD tests (one TestServer suite in `datamile-tests`, plus `datamile-logic`):
- a group carries 0-based ascending positions into `targets` and no count field
- group order follows the Grouper `groups` list, not the View order
- empty groups are omitted
- an Entity appears in every group its Grouper selected
- an Entity with no group at a level is absent from that level
- chained Groupers nest in request order, and every level points at top-level `targets`
- a chain cross-tabulates: an Entity appears in the leaf for every combination of groups it selected
- an album and a film that select the same group land in that group
- an unknown Grouper name is a `400` that names the field
- `groups` is absent when `groupers` was omitted

Acceptance criteria:
- [ ] groups are position lists over the returned rows, with the spec order and no count
- [ ] chained Groupers nest and point at the top-level rows
- [ ] `groups` appears only when `groupers` was requested
- [ ] an unknown Grouper name is a `400`

Checks: `devenv shell -- cargo test -p datamile-logic -p datamile-tests` once.

## #4: [ ] The web app queries one screen through `POST /api/view` with Presets

Scope: The web app sends one `POST /api/view` per screen. The request uses the
active Preset's `set` and `sequence` from the `presets` wire, `branches` for
row data, and `groupers` for the sidebar. The screen renders rows from
`targets` (including `tree`) and the sidebar from `groups` in the same
response. A focused single-Entity read uses a set with that Media type and id,
no groupers, and `branches: [[]]`. The client sends no `VIEW_REQUEST`,
`SHELF_REQUEST`, or `GROUP_REQUEST`. Delete the old WebSocket request frames,
their server handlers, and their tests in the same change. The client still
navigates with the old manifest data until `specs/presets` #2.

Blocked by: #1, #2, #3, and `specs/presets` #1

Spec: `specs/api-view/spec.md` sections 4, 7, and Testing Decisions seam 3; `specs/presets/spec.md` Testing Decisions seam 3.

TDD tests (bun tests in `interfaces/web-app`, plus one TestServer scenario in `datamile-tests`):
- one screen sends one `POST /api/view` request with the active Preset's `set` and `sequence`, `branches`, and `groupers`
- rows render from the response `tree`, and groups resolve through the returned rows
- a single-Entity focus read uses `branches: [[]]`
- a `LOGIC_UPDATE` reload refreshes the screen through `POST /api/view`
- the client sends no `VIEW_REQUEST`, `SHELF_REQUEST`, or `GROUP_REQUEST`
- one TestServer scenario loads a config with one shelf Preset, reads it from `INIT`, sends its `set` and `sequence` to `/api/view`, and asserts the returned rows

Acceptance criteria:
- [ ] the web app fetches rows, tree data, and groups with one `POST /api/view` per screen
- [ ] the query uses the active Preset's `set` and `sequence`
- [ ] the client sends no old WebSocket view request, and the old frames, handlers, and tests are gone
- [ ] the bun tests and the Preset-to-View TestServer scenario pass

Checks: `devenv shell -- cargo test -p datamile-tests` and `bun run test` in `interfaces/web-app`, once.
