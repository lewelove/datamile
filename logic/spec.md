## Problem Statement

The current logic layer couples presentation layouts (`Library` and `Cabinet`) directly into Lua configuration and Rust query engines, duplicates predicate and sorting logic inside `Shelf` definitions, unwraps **Locks** behind the author's back before passing them to logic hooks, hardcodes `Group` output shapes without allowing user formatting or custom group sorting, and fragments querying across three separate WebSocket request types (`VIEW_REQUEST`, `GROUP_REQUEST`, `SHELF_REQUEST`) scoped to a single `media_type` by ID rather than **Entity key**. As a result, clients cannot compose arbitrary filters, orders, multi-media views, and custom projections at inference time.

## Solution

Strip the engine's logic layer down to five orthogonal config primitives—**Filter**, **Grouper**, **Order**, **Formatter**, and **Shelf**—and replace the fragmented query APIs with a single inference-time `POST /api/view` endpoint:

- **Unified bare-lock `(ctx)` contract:** Every Lua logic hook receives `(ctx)` containing the bare literal **Lock** (`{ [media_type]: { ... } }`) with zero hidden unwrapping.
- **Unified `media` guard:** Declaring `media` on any primitive strictly restricts evaluation and queries to those **Media types**; omitting `media` (`nil`) makes the primitive generic across all **Media types**.
- **Explicit Filter vs. Grouper shapes:** `Filter` returns `bool`; `Grouper` returns `table<string, bool>` (`{ [key] = bool }`) and may optionally define a group-level `sort(ctx)`. Both share a single inference-time query model where pinned groupers act as filters inside `filters`, and at most one unpinned `grouper` splits results into groups.
- **Freeform inference-time `Formatter`:** Runs on each resulting ordered group list (flat or grouped) and returns arbitrary JSON under `formatted`.
- **`EntityKey`-loadbearing `/api/view`:** Supports single-media and multi-media queries, explicit `targets` (`EntityKey[]`) chaining, and opt-in `entities` output (`{ media_type, id, dir }`) directly on each group outside `formatted`.
- **`Library` and `Cabinet` removed from config:** They move entirely to client/inference-time presets built on top of `POST /api/view`.

## User Stories

1. As a config author, I want `d.filter` to strictly return a boolean and `d.grouper` to strictly return a `{ [key] = bool }` map from bare **Locks**, so that invalid return shapes fail loudly during indexing rather than silently misclassifying **Entities**.
2. As a config author, I want a `d.set(val, fallback?)` standard library helper in Lua, so that tag lists and scalars from a **Lock** can be turned into `{ [key] = true }` maps in one concise expression.
3. As a config author, I want an optional `sort(ctx)` hook on `d.grouper`, so that I can define custom semantic bucket ordering (such as monochrome-to-saturated chroma bands or bucket-size sorting) right in config without cluttering API queries.
4. As a config author, I want `d.shelf` to compose inline or referenced `filter` predicates and `order` functions with static Phase 0 compatibility checking, so that curated views don't duplicate existing filter or order logic.
5. As a config author, I want to define `d.formatter` functions (such as `label`, `sublabel`, or custom card projections) that operate over collided `(filter, order)` lists, so that clients can request tailored summaries, strings, or structured payloads in one round-trip.
6. As a multi-media collector, I want all logic primitives to support either a `media` guard (`"album"` or `{"album", "film"}`) or `media = nil` (generic), and to receive `(ctx)` with bare **Locks**, so that single-type rules stay safe without manual boilerplate while generic rules work cleanly across `album`, `film`, and other **Media types**.
7. As a client developer, I want a single `POST /api/view` endpoint that unifies filtered lists, grouped sidebars, and shelf queries—and allows arbitrary combinations of `filters`, pinned groupers, a single optional `grouper`, `order`, and multiple `formatters` in one call—so that clients control composition dynamically at inference time.
8. As a client developer, I want `groups` in `/api/view` to return unique entity identities (`media_type`, `id`, `dir`) outside `formatted` when `entities: true` is requested, and to accept `targets: EntityKey[]` as input, so that multi-media results never collide on `id` and can chain directly into `/api/view`, `/api/x`, `/api/media`, and `/api/update`.
9. As a client developer, I want `INIT` and `LOGIC_UPDATE` to broadcast explicit `filters`, `groupers`, `orders`, `formatters`, and `shelves` metadata (including `media` scopes and `label`s) even when zero **Entities** are indexed, so that UIs render controls deterministically on cold start.

## Implementation Decisions

- **Lua Config DSL (`datamile-lua` & `datamile-lua-domain`):**
  - Remove `datamile.library` and `datamile.cabinet` registration functions and their fields from `LogicManifest`.
  - Add `d.set(val, fallback?)` in `datamile-lua` to convert a scalar or sequential array into `{ [tostring(item)] = true }`, returning `{ [fallback] = true }` (or `{}`) when blank/nil.
  - Retain `d.filter(name, { media?, label?, match })`: `match(ctx)` receives `{ lock, media }` and must return a `boolean` (non-boolean return errors at evaluation/indexing).
  - Update `d.grouper(name, { media?, label?, group, sort? })`: `group(ctx)` receives `{ lock, media }` and must return a table mapping string keys to booleans (non-table, non-string key, or non-boolean value errors at evaluation/indexing). Remove `index`, `count`, and `reverse` fields from `GrouperDef`. Optional `sort(ctx)` receives `{ items, key, total, options }` at inference time and returns a `SortKey`.
  - Retain `d.order(name, { media?, label?, sort })`: `sort(ctx)` receives `{ lock, media }` and returns a `SortKey`. Remove `reverse` from `OrderDef` and from query inputs.
  - Add `d.formatter(name, { media?, label?, format })`: `format(ctx)` runs at inference time receiving `{ items, key, total, options }` and returns any JSON-serializable Lua value.
  - Update `d.shelf(name, { media?, label?, filter?, order? })`: `filter` may be an inline `fn(ctx)` (boolean predicate), a registered `filter` name, a pinned grouper `{ grouper, key }`, or a list of such filter references (intersected); `order` may be an inline `fn(ctx)` or a registered `order` name. Inline functions are registered internally and inherit `shelf.media`. Remove `reverse` from `ShelfDef`.
  - Phase 0 static validation (`datamile-media` / `datamile-lua-domain`) verifies every `media` entry names a registered **Media root**, and every `shelf` only references `filter`/`order` primitives whose `media` guard covers `shelf.media` (`ref.media == nil` or `shelf.media ⊆ ref.media`).
  - All logic metadata (`filters`, `groupers`, `orders`, `formatters`, `shelves`) exposes `media: Option<Vec<String>>` (`None` = generic, `Some([...])` = guarded) and resolved `label`.
- **Bare-Lock Evaluation & Index Engine (`datamile-logic` & `datamile-media`):**
  - Pass the bare **Lock** (`serde_json::Value` parsed from `<type>.lock.json` including its outer `<media_type>` wrapper key) and `media` (`{ lock, media }`) to all index-time hooks (`filter`, `grouper`, `order`, inline `shelf`), never the unwrapped inner entity.
  - Apply the unified `media` guard during indexing and `reload_manifest`: a primitive runs on an **Entity** iff `primitive.media` is `None` or contains `entity.media_type`.
  - Keep `TypeIndex` partitioned by `media_type` with `RoaringBitmap`s per `filter` and per `(grouper, key)`, plus stored `SortKey`s per `(uid, order)` so multi-media queries can sort across **Media types** cleanly.
  - Maintain pre-built Lua **Lock** tables (or registry handles) inside a dedicated single-threaded Lua Query Actor (mirroring `datamile-mpd`'s actor pattern) in `datamile-server`, kept in sync on `scan_library`, `reload_manifest`, and `MEDIA_UPDATED`, so inference-time `formatter.format(ctx)` and `grouper.sort(ctx)` assemble `ctx.items` by pushing table references without re-parsing JSON per request.
- **Unified `POST /api/view` Endpoint (`datamile-server`):**
  - Request payload fields:
    - `media`: optional array of **Media types** (defaults to unique `media_type`s in `targets` if `targets` is provided, else all registered **Media types**; rejects `400` on unknown **Media types** or if `targets` contains a `media_type` outside explicit `media`).
    - `targets`: optional array of **Entity keys** (`{ media_type, dir }`) restricting candidate **Entities** before filtering (rejects `400` on invalid/unregistered `media_type` or non-absolute paths; unknown **Entity dirs** yield empty match or explicit error per policy—see Further Notes).
    - `shelf`: optional **Shelf** name.
    - `filters`: optional array of items, each either a `Filter` name string or a pinned **Grouper** object `{ grouper, key }` (rejects `400` if a **Grouper** name is passed unpinned as a string, or if a `Filter` name is passed in `{ grouper, key }`, or if a name is unknown).
    - `grouper`: optional single **Grouper** name string (rejects `400` if unknown).
    - `order`: optional **Order** name string (overrides `shelf`'s default order if `shelf` is also set; rejects `400` if unknown).
    - `formatters`: optional array of **Formatter** name strings (rejects `400` if unknown).
    - `entities`: optional boolean (default `false`); when `true`, includes `entities: [{ media_type, id, dir }, ...]` on each group outside `formatted`.
    - `options`: optional arbitrary JSON passed through to `ctx.options` in `formatter.format(ctx)` and `grouper.sort(ctx)`.
  - **Unified Guard Enforcement:** Before executing the query, validate that for every primitive referenced in `shelf`, `filters`, `grouper`, `order`, and `formatters`, either `primitive.media` is `None` or the resolved view scope $M$ is a subset of `primitive.media`. Any mismatch returns `400 Bad Request`.
  - **Collision Execution Order:**
    1. Per `m ∈ M`, intersect `targets[m]` (if given), `shelf` filter bitmap (if given), and all `filters` / pinned groupers via `RoaringBitmap`. Compute `total` across all `m ∈ M`.
    2. If `grouper` is omitted, form 1 group (`key: null`) containing the intersected set (even when `total == 0`). If `grouper` is set, split by every bucket key having at least one matching entity across `M`, omitting empty buckets.
    3. Within each group, sort all `(m, uid)` entries across `M` by `(SortKey, media_type, uid)` using `request.order or shelf.order`, or deterministically by `(media_type, id)` if no order is active.
    4. If `grouper` is set, order the groups by evaluating `grouper.sort(ctx)` per group when defined, otherwise sort groups alphanumerically by `key`.
    5. For each group, evaluate every requested `formatter.format(ctx)` with `ctx = { items: [{ lock, media }, ...], key, total, options }` into `group.formatted[name]`, and attach `group.entities` if `entities == true`.
  - **Response shape:** `{ groups: [ { key: string | null, entities?: [{ media_type, id, dir }], formatted?: { [name]: any } } ] }`.
- **WebSocket & State Cleanup (`datamile-server`):**
  - Remove `VIEW_REQUEST`, `GROUP_REQUEST`, `SHELF_REQUEST`, `VIEW_DATA`, `GROUP_RESULT`, `SHELF_DATA` handling from the WebSocket API.
  - Update `INIT` and `LOGIC_UPDATE` payloads to broadcast the new `LogicManifest` (`filters`, `groupers`, `orders`, `formatters`, `shelves`) without `libraries`, `cabinets`, or precomputed `shelves` ID lists.

## Testing Decisions

- **Proposed testing seams:**
  1. **`datamile-lua-domain` config & evaluation seam:** Load Lua configs through `DomainLuaEngine` to verify Phase 0 validation (including `shelf` media compatibility), `d.set`, bare-lock `{ lock, media }` delivery, `media` guard skipping, and fail-fast errors on invalid `filter` / `grouper` return types.
  2. **`datamile-logic` query & collision seam:** Exercise `LogicEngine` directly with multi-type **Entities** (`album` and `film`), testing boolean `RoaringBitmap` intersections, pinned groupers, single unpinned grouper splitting, cross-media `SortKey` ordering, and `EntityKey` lookup/targeting.
  3. **`datamile-server` HTTP/WS seam (`POST /api/view` & `/ws`):** Exercise `secured_router` via `oneshot` requests (with real `DomainLuaEngine` / `LogicEngine` backed by temporary locks or fixture backend) to test end-to-end guard rejections (`400`), `grouper.sort`, multiple `formatters` (`label`, `sublabel`), `entities: true` outside `formatted`, `targets` chaining, `shelf` collisions, and `INIT`/`LOGIC_UPDATE` manifest payloads.
- **What makes a good test here:** Tests assert on observable outputs (returned `groups`, `entities`, `formatted` JSON, `400` error responses, and index/config validation failures) through public engine and router interfaces, using known literal fixture locks rather than mocking internal bitmaps or Lua helpers.
- **Prior art:** Existing `DomainLuaEngine` tests in `datamile-lua-domain`, `LogicEngine` partitioning tests in `datamile-logic`, and `api::router` / `secured_router` tests in `datamile-server`.

## Out of Scope

- Migrating `interfaces/web-app` (`LibrariesView`, `CabinetsView`, `Sidebar`, `collection.svelte.ts`, `view.svelte.ts`, `persistence.svelte.ts`) to client-side presets and `POST /api/view` (to be specified separately once the backend contract lands).
- Removing `mpd_bridge`'s temporary `"album"` restriction or replacing MPD with `datamile-mpv`.
- Pagination / `limit` & `offset` parameters on `POST /api/view` (can be passed via `options` to formatters or added as native slicing later).
- Updating user dotfiles (`~/.config/datamile`) until the new DSL lands.

## Further Notes

- **Handling missing `targets` in `POST /api/view`:** Decide during implementation whether an `EntityKey` in `targets` that is absent from the `Entity index` should simply be omitted from the candidate bitmap (consistent with passing a stale selection/queue) or fail the request with `400`/`404`. Omitting missing targets allows `targets` to behave naturally as a set-intersection constraint alongside `filters` while `total == 0` stays observable.
- **No reserved `ids` formatter:** Dropping `ids` as a special-case formatter keeps `formatted` 100% user-defined; clients needing entity identities request `entities: true` and read `group.entities`.
- **`media` fallback removal in `logic.lua`:** The current legacy fallback defaulting `def.media == nil` to `"album"` must be removed so omitted `media` consistently means unguarded generic execution everywhere.

