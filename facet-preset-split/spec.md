# facet-preset-split

## Problem Statement

The code still models sidebar grouping and presentation with names and shapes that
differ from the target model. Configuration declares a Grouper instead of a
Facet. Filter, Order, and Grouper definitions accept a Media type list and an
interface label. Presets carry the old `set`, `filters`, `orders`, and `groupers`
fields, and the server fills in resolved `predicate` and `sequence` defaults on
the wire. Actions carry `label` and `description` in a flat map.

The bootstrap snapshot is split across nested `logic` maps, a media Entity map,
and an action map. There is no `GET /api/init` route. Clients read Entity data
from the `/api/media` read routes, and the View request and response still use
`set`, `groupers`, `groups`, and inline row trees.

Configuration authors, HTTP callers, and the web app need one target contract:
Facets with `reads`, `select`, and `values`. Interface text in Presets. A
verbatim Preset wire with action Presets. A top-level init snapshot. A View
query with `predicate`, `sequence`, `split`, and `branches`, returning `targets`,
`trees`, and `buckets`. Entity data reads through `POST /api/view`.

## Solution

Move the engine and HTTP interface to the target model in `logic-model.md`,
`presets.md`, `actions.md`, `http.md`, `view.md`, and `update.md`.

Configuration declares Filter, Order, and Facet with reads and hooks. Logic
units carry engine data only. Presets carry labels, descriptions, action
offerings, ready-made View values, and references. Actions carry a name and
`run`. The snapshot is available at `GET /api/init` and inside the socket `INIT`
frame with top-level sections and a revision. Presets are validated and emitted
verbatim in natural key order with declaration order for references. The View
request and response use the target predicate, split, and tree shapes. All
Entity data reads use `POST /api/view`. The old `/api/media` read routes
are retired in `retire-media-read-api`. The web app consumes the new snapshot,
Preset and Action contracts, and View response.

The live socket subscription protocol and push-only update frames belong to
`ws-view-subscriptions`.

## User Stories

1. As a configuration author, I want to declare a Filter with `reads` and `match`, so that the Filter evaluates the Lock paths it names without a separate Media type list or label.
2. As a configuration author, I want to declare an Order with `reads` and `sort`, so that the Order defines one sort key per covered Entity.
3. As a configuration author, I want to declare a Facet (current Grouper) with `reads`, `select`, and optional `values`, so that buckets use an ordered facet value list owned by the engine.
4. As a configuration author, I want a Facet `values` table or function to order observed values, so that View buckets and the snapshot use one stable order.
5. As a configuration author, I want invalid read lists, duplicate reads, unknown Media types, wrong hook returns, and bad `values` results to fail loudly with names, so that broken configuration does not load silently.
6. As a configuration author, I want Logic units to reject interface fields such as `label` and `description`, so that interface text has one owner in Presets.
7. As a configuration author, I want an Action declaration to accept only `run`, so that Action behavior stays engine data and interface text stays in Presets.
8. As a configuration author, I want action Presets to name declared Actions, so that a screen can show Action labels and descriptions for the interface.
9. As a configuration author, I want Presets to declare optional `label`, `description`, `action`, `predicate`, `sequence`, `split`, and `presets`, so that a Preset carries ready-made View values and interface data.
10. As a configuration author, I want unknown Preset fields and undeclared primitive or Action references to fail configuration load, so that a reload cannot leave invalid options in a client.
11. As a configuration author, I want Preset references to reject duplicates and cycles, so that client composition always terminates.
12. As an HTTP caller, I want `GET /api/init` to return one snapshot with `revision`, declared `media` names, `filters`, `orders`, `facets`, `presets`, `actions`, and `ui_state`, so that bootstrap data comes from one route.
13. As an HTTP caller, I want `filters` and `orders` as natural name arrays and `actions` as a natural name array, so that I can discover primitive and Action names without parsing metadata maps.
14. As an HTTP caller, I want `facets` keyed by Facet name in natural name order with each ordered value list, so that I can build facet menus and understand bucket order.
15. As an HTTP caller, I want `media` to list declared Media type names only, so that the init snapshot stays a configuration snapshot and Entity data comes from Views.
16. As an HTTP caller, I want Presets to arrive verbatim in natural role and name order with reference arrays in declared order, so that the wire matches the configuration exactly.
17. As an HTTP caller, I want `presets` to include `description` and `action` only when declared, so that action offerings carry interface text without defaults added by the server.
18. As an HTTP caller, I want `GET /api/init` to share its snapshot builder with the socket `INIT` frame, so that both transports expose the same fields.
19. As a View caller, I want `POST /api/view` to accept exactly `predicate`, `sequence`, `split`, and `branches`, so that the request grammar follows the target View model.
20. As a View caller, I want predicates for `media`, `media` with `id`, `filter`, `facet`, `facet` with `value`, `order`, `and`, `or`, and `not`, so that queries use named primitives over the one universe.
21. As a View caller, I want unknown predicate names, fields, value types, facet values, and Media types rejected with field paths, so that bad queries fail at the boundary.
22. As a View caller, I want a known Media type with an unknown Entity id to select nothing, so that absence is data rather than an error.
23. As a View caller, I want `split` to take a non-empty ordered list of facet leaves with unique Facet names, so that buckets nest in the requested order.
24. As a View caller, I want bucket order to follow the Facet value order and bucket membership in canonical target identity order, so that bucket data is stable when View sequence changes.
25. As a View caller, I want a multi-valued Facet to place a target in each matching bucket while keeping targets with an absent value in the parent bucket, so that bucket overlap reflects facet value membership.
26. As a View caller, I want `branches` as either one path list for every target or a map per Media type, so that row tree projection fits the caller's rendering needs.
27. As a View caller, I want `trees` keyed by Media type and Entity id when `branches` is requested, so that a client looks up a row tree by target identity.
28. As a View caller, I want `branches: []` to return the full Lock envelope and `branches: [[]]` to return the whole Entity object, so that full Entity reads use the View API.
29. As a View caller, I want a focused Entity read to be a View with `predicate: { media, id }` and `branches: [[]]`, so that one read path serves Entity details.
30. As a View caller, I want missing tree keys and array positions represented by absence and `null` under the View rules, so that tree projection does not invent data.
31. As an HTTP caller, I want all Entity data reads to use `POST /api/view`, so that my client reads Entities from one route.
32. As a configuration author, I want old Logic fields, old Preset fields, and old Action fields to fail configuration load with no compatibility aliases, so that configuration matches the target model.
33. As a web app user, I want the app to load the new init snapshot and Preset and Action data, so that menus and action labels come from Presets.
34. As a web app user, I want the album grid and drawers to read rows and trees from the new View response, so that Entity detail and grouping work through the target View API.
35. As a web app user, I want the app to use `POST /api/view` instead of `/api/media` read routes, so that Entity data comes from one API.
36. As an Update pass operator, I want the pass to keep evaluating changed and new Entities, rerun Facet `values` hooks, and publish one index, so that Logic and buckets remain current after an update.
37. As an automation caller, I want validation errors to use the HTTP error body with a field path and status code, so that scripts can report failures clearly.

## Implementation Decisions

- Follow `logic-model.md` for Filter, Order, and Facet declarations and behavior. Remove `media` and interface label fields from Logic unit definitions. Coverage comes from the first segment of each read. A Facet has `reads`, required `select`, and optional `values`. Filter, Order, and Facet evaluation and validation follow the design rules.
- Follow `update.md` for the pass result. Changed and new Entities are evaluated. Clean Entities keep stored results. Facet `values` hooks run over observed values. A path conflict or bad facet value result keeps the previous Entity index active.
- Follow `presets.md` for Preset identity, allowed fields, validation, reference graph, client composition, and wire emission. Presets are emitted verbatim. Map keys use natural name order. Reference lists preserve declaration order. Action Presets name declared Actions.
- Follow `actions.md` for Action declarations and the action wire. An Action accepts `run` only. The snapshot `actions` array carries sorted declared names. Action text lives in Presets.
- Follow `http.md` for the `/api/init` snapshot. The snapshot builder is shared by HTTP and the socket `INIT` body. The revision increments on each committed server state publish. The snapshot carries declared Media type names, not Entity data.
- Follow `view.md` for the View request and response contract. Replace `set` with `predicate`, replace `groupers` with `split`, replace `groups` with `buckets`, and move row trees into the `trees` section. Use the target bucket, tree, validation, and cost rules.
- Move all Entity data reads to `POST /api/view`, including single Entity reads and full Lock reads through branches. The `/api/media` read routes stay until `retire-media-read-api` removes them. Command routes outside Entity data reads remain outside this spec.
- Remove compatibility aliases for removed configuration fields, snapshot fields, and View request and response fields. Old shapes fail validation.
- Update the web app data layer for the new snapshot, Preset and Action contracts, and View response. Keep the current live socket handling until `ws-view-subscriptions` lands, and update only the payload shapes those handlers consume.
- Keep `GET /api/init` and the socket `INIT` body on one builder so the two transports cannot drift.
- Preserve `design/` as the target owner. Spec behavior points to the design documents and does not copy their full model.

## Testing Decisions

- Test external behavior through the highest available seams: daemon configuration load and HTTP routes for engine, snapshot, and View behavior, plus existing web app store and component seams for UI data use.
- The primary seam is the daemon integration fixture: load a configuration, inspect `GET /api/init`, call `POST /api/view`, trigger an Update pass or Reload, and check responses and validation errors. Existing daemon integration suites for config, View, Presets, Actions, reload, and empty configuration are the prior art.
- Use `datamile-logic` unit tests for pure engine invariants that are hard to observe cleanly through the daemon, such as Order tuple comparison, Facet value validation, and bucket membership rules. Existing logic unit suites are the prior art.
- Use web app tests at the library store and data mapping seam for the init snapshot, Preset composition, Action labels, and View response mapping. Existing web tests for collection, Presets, Actions, and View are the prior art.
- Tests assert user-visible results: loaded configuration behavior, snapshot JSON fields and order, View `targets`, `trees`, and `buckets`, validation errors with field paths, and rendered or stored web data.
- Tests must include a failing case for old configuration fields and old View fields, a multi-valued Facet bucket overlap case, a nested split order case, a single Entity View read, a full Lock View read, and a web app path that no longer calls a media read route.
- Do not add tests that mirror internal map layout or private helper structure. Test through public functions and transport boundaries.

## Out of Scope

- The live socket protocol, revision-based update frames, error frames, and View subscriptions belong to `ws-view-subscriptions`.
- MPD primitives, playback sessions, `GET /api/sessions`, playback Actions, and `SESSIONS_UPDATE` emission belong to `mpd-playback`.
- Search and pagination, Media type counts, multi-client UI state sync, literal target lists, playlist compositions, and the other areas listed as coverage gaps in `design/README.md` are out of scope.
- Interface declarations beyond Presets, system control routes, HTTP security, image routes, and general CLI behavior are out of scope.
- Lock schema, Compile, Discovery, and image behavior are out of scope except where existing Update pass behavior consumes the changed Logic model.

## Further Notes

- Blocked by nothing. This spec unblocks `ws-view-subscriptions`.
- The spec is a work description. The target behavior lives in `design/logic-model.md`, `design/presets.md`, `design/actions.md`, `design/http.md`, `design/view.md`, and `design/update.md`.
- `/code-review` reads this spec, the design, `CODING_STANDARDS.md`, and the diff. It does not read local tickets.
- If implementation shows that the design is unclear, contradictory, or impractical, stop and discuss with the user before editing design, this spec, or the code.
