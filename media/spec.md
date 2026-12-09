# Media Reference Standard and Scalar Info Contract

## Problem Statement

Datamile's core engine is intentionally media-agnostic: it knows nothing about albums, films, physical releases, or games, and relies entirely on user configuration to define every **Media root**, **Node**, **Tag**, **Object**, and **Image**. While that gives collectors complete control, it creates a gap between the engine and **Interfaces**, players, and **Actions**:

1. **No interoperability contract for Interfaces.** Today, **Interfaces** and playback bridges depend on ad-hoc assumptions about which keys exist in a **Lock**, what types they carry, and what **Node** hierarchy an **Entity** uses. Without a shared **Media** reference standard, every new **Media type** or **Interface** risks incompatible lock layouts.
2. **Conflation inside `objects` and `tags`.** Technical, structural, and instance-state facts (measurements, format specs, counts, availability/runtime flags) currently live inside `objects` under an untyped map, forcing downstream consumers to probe raw JSON with defensive fallbacks. Moving those facts into `tags` would pollute full-text search with technical numbers and mix mutable editorial metadata with derived instance state, while also exposing callers to list values where single scalars are expected.
3. **No canonical reference implementation.** Collectors cloning Datamile have no authoritative, composable Lua reference implementations for common **Media types**, nor documentation defining the minimum lock contract an **Interface** expects.

## Solution

Split the problem cleanly into two layers:

1. **A scalar-only `.info` primitive in the media-agnostic engine:** Introduce `.info` as a first-class, user-defined, non-searchable, scalar-only metadata section alongside `tags` and `objects` on every **Entity** and **Node** in a **Lock**. The engine enforces only structural shape (flat key-to-scalar pairs, sorted and byte-stable) and never hardcodes **Media types** or field names.
2. **The `datamile-media` reference standard layer:** Establish `datamile-media` as a decoupled standard specification and reusable Lua reference implementation suite sitting above the engine and below **Interfaces** and **Actions**. For each supported **Media type**, `datamile-media` standardizes the **Node** graph layout, `tags`, `info`, `objects`, `images` namespaces, and **Action** contracts so independent **Interfaces** and user configs interoperate cleanly.

## User Stories

1. As a collector, I want the core engine to remain completely media-agnostic, so that I am never forced into built-in schemas or hidden defaults.
2. As a collector, I want a dedicated `.info` section on **Entities** and **Nodes** declared through the same hook pattern as `tags` and `objects`, so that my schema definitions stay uniform and easy to override per key.
3. As a collector, I want `.info` values to be excluded from catalog text search, so that searching by title, artist, or editorial keywords does not falsely match technical specs or boolean flags.
4. As a collector, I want **Lock** compilation to reject lists, nested tables, and non-finite numbers inside `.info`, so that schema mistakes fail loudly at **Compile** time instead of silently breaking an **Interface**.
5. As a collector, I want editorial **Tags** separated from derived technical `.info`, so that metadata write-back tools never confuse embedded catalog tags with computed file or instance facts.
6. As a collector, I want a reference implementation suite (`datamile-media`) for common **Media types**, so that I can adopt working, standard-compliant schemas out of the box or override individual hooks without rewriting everything from scratch.
7. As a collector, I want to manage both playable and non-playable **Media types** (such as physical editions, films, or games) under one unified architecture, so that all my collections share one engine and tooling model.
8. As an **Interface** developer, I want a formal per-**Media type** reference standard covering **Node** topology, `tags`, `info`, `objects`, `images`, and **Actions**, so that any compliant **Entity** works predictably across multiple **Interfaces**.
9. As an **Interface** developer, I want every `.info` value to be guaranteed a single scalar (never an array or nested map), so that UI components and players can consume `.info` fields without type-gymnastics or nested traversal.
10. As an **Interface** developer, I want `.info` included on the lightweight **Entity** surface pushed at startup and update time, so that grids, badges, and status views render without fetching every full **Lock**.
11. As a player or transport bridge developer, I want typed access to `.info` fields on playable **Nodes**, so that playback metadata extraction does not rely on probing untyped JSON objects.
12. As a **Logic manifest** author, I want `d.library`, `d.filter`, `d.grouper`, `d.order`, and `d.shelf` hooks to read `.info` directly on the **Entity**, so that I can sort and filter by technical specs, durations, or instance state.
13. As a schema author, I want `objects` and `id`/`sort` hooks to read already-computed `.info` fields during **Compile**, so that derived identity or structured objects do not recompute the same facts.

## Implementation Decisions

### 1. Lock Format & Scalar Info Primitive (`datamile-lock`)

- **New top-level lock section (`info`):** Both root **Entities** and child **Nodes** gain an optional `info` section serialized in fixed key order: `id`, `location`, `tags`, `info`, `objects`, `images`, `nodes`. Empty `info` maps are omitted from serialized **Locks**, matching existing section rules.
- **Strict scalar-only invariant:** Unlike `tags` (which permits homogeneous scalar lists) and `objects` (which permits arbitrary nesting), `info` accepts only flat key-to-scalar pairs (`string`, `integer`, finite `float`, `boolean`). Arrays/lists, nested tables, and non-finite numbers are rejected at parse and **Compile** time with an error naming the offending key.
- **Empty vs meaningful zero/false values:** Empty strings and `null`/`nil` values are omitted during normalization, while `0`, `0.0`, and `false` are preserved as valid values. Keys are stored in sorted order for byte-stable **Lock** output.
- **Shared scalar core & typed accessors:** Share scalar parsing and normalization logic between `tags` and `info` rather than duplicating validation code. Provide typed Rust read accessors on `info` (text, integer, float, boolean) so downstream crates never probe untyped JSON values.
- **Zero built-in key assumptions:** `datamile-lock` validates only the structural scalar-map invariant and imposes no required or reserved key names inside `info`.

### 2. Lua DSL & Compile Pipeline (`datamile-domain`)

- **Uniform hook registration:** Expose `entity.info(name, fn)` on both `d.media` and `d.node` definitions, matching the signature, naming validation, and override semantics of `entity.tag` and `entity.object`. Each call registers one scalar-returning hook for key `name`.
- **Deterministic hook evaluation order:** Evaluate **Compile** hooks for each root **Entity** and child **Node** in the fixed order: `ctx` → `tags` → `info` → `objects` → `id` (on root) or `sort` (on **Node**) → `images` → child `nodes`. Expose `ctx.info` as soon as `info` finishes so `objects`, `id`, `sort`, `images`, and child **Nodes** can read earlier `info` values.
- **Non-finite rejection before JSON conversion:** Reject non-finite numbers (`NaN`, infinity) returned from `.info` hooks on the Lua side before serialization, matching the existing `tags` guard so values never turn silently into `null`.

### 3. Indexing, Surface Projection & Playback Metadata (`datamile-logic`, `datamile-domain`, `datamile-server`)

- **Search exclusion:** `EntityRecord` continues indexing `tags` text values into search texts and explicitly excludes `info` values.
- **Entity surface (`INIT` and `MEDIA_UPDATED`):** Include `info` in the compact surface projection stored as `dict_raw` and broadcast to **Interfaces**, keeping `raw_json` and `dict_raw` as strings in `EntityRecord` without retaining parsed ASTs in idle memory (per ADR-0001).
- **Logic evaluation:** Pass the full compiled **Entity** (including `info`) to **Logic manifest** hooks (`d.library`, `d.filter`, `d.grouper`, `d.order`, `d.shelf`).
- **Typed playable metadata extraction:** Update playable metadata ingestion to read duration and related playback fields from typed `Node` `info` accessors (with editorial fields remaining on `tags`), eliminating untyped `objects` JSON probing.

### 4. The `datamile-media` Reference Standard Concept

- **Strict separation from the engine:** `datamile-media` lives outside the core engine crates as a reference standard specification and reusable Lua module suite. Nothing in `datamile-domain`, `datamile-lock`, `datamile-logic`, or `datamile-server` imports or hardcodes `datamile-media` schemas.
- **Five-part interoperability contract per Media type:** Each standardized **Media type** in `datamile-media` defines a clear, versioned contract that **Interfaces** and **Actions** can target:
  1. **Node graph topology:** The expected **Node** hierarchy, **Location** kinds (file-backed playable **Nodes**, directory **Nodes**, or virtual **Nodes**), and ordering expectations.
  2. **Tag contract (`tags`):** Standardized editorial/catalog **Tag** names, scalar-vs-list shapes, and optionality rules.
  3. **Info contract (`info`):** Standardized scalar-only technical, structural, and instance-state keys at both the root **Entity** and child **Node** levels (distinguishing universal interface/playback expectations from media-family technical specs).
  4. **Object & Image contracts (`objects`, `images`):** Standardized nested/structured **Object** shapes (such as theme palettes or launch/profile structures) and canonical **Image** namespace names.
  5. **Manifest & Action contracts:** Recommended **Entity manifest** / sidecar file conventions and canonical **Action** names (both **Generic actions** and **Scoped actions**) that **Interfaces** surface when declared in the **Action map**.
- **Composable reference implementations:** Reference Lua implementations in `datamile-media` are structured as configurable, `require`-able modules built with `d.*` primitives and `d.media` / `d.node`. Because all hooks register per key, users can adopt a reference **Media type** directly or selectively override individual `tag`, `info`, `object`, `image`, or `ctx` hooks in their configuration.
- **Graceful degradation by Interfaces:** Compliant **Interfaces** rely on the documented contract for each **Media type** they support, distinguish required baseline fields from optional enrichments, and never fail when optional standard keys are omitted.

### 5. Existing Consumer Alignment

- Migrate existing `web-app` and bundled **Action** consumers off `objects.info` onto top-level `info` so existing tooling stays consistent with the `.info` contract (while keeping `objects` for structured non-scalar payloads such as color palettes).
- Defer defining the concrete per-field catalogs for individual **Media types** (audio releases, physical media formats, film, games, etc.) to follow-up standard-definition specs once this structural contract lands.

## Testing Decisions

Tests will exercise public crate interfaces and full **Compile** / server boundaries rather than internal helpers, following existing integration-test patterns:

- **Lock serialization & validation (`datamile-lock`):** Verify `.info` key ordering in serialized **Locks**, omission of empty `info` / empty strings / nulls, preservation of `0` and `false`, rejection of arrays/lists, nested tables, and non-finite floats, typed accessors (`text`, `number`, `float`, `bool`), and `truncate(depth)` preserving `info` at kept levels.
- **Schema compilation & hook order (`datamile-domain`, `datamile-tests`):** Verify `entity.info(name, fn)` compiles on both `d.media` and `d.node`, verify hook execution order (`ctx` → `tags` → `info` → `objects` → `id`/`sort`), verify compile failures name the offending key when a hook returns a table/list or non-finite float, and verify `PlayableMeta` reads typed `node.info`.
- **Logic, search & WebSocket surface (`datamile-logic`, `datamile-server`, `datamile-tests`):** Verify `info` appears on `SurfaceEntity` (`INIT` and `MEDIA_UPDATED`), verify **Logic manifest** hooks can filter/group/order by `entity.info`, and verify substring search queries match `tags` and `id` but never match `info` values.
- **Web app type & view checks (`web-app`):** Verify updated TypeScript lock/surface types and unit tests covering `info` field reads.

## Out of Scope

- Defining the exact, concrete key lists, types, and **Node** names for specific **Media types** (such as `album`, `lp`, `cd`, `cassette`, `film`, or `game`); each media standard will be specified separately after this foundational contract.
- Writing the `datamile-media` Lua modules or reference standard documentation for individual **Media types**.
- Generalizing `datamile-server`'s MPD transport bridge into a multi-media playback engine (e.g., video/game launching).
- Adding multi-media UI views to `web-app` beyond updating its existing `info` reads.

## Further Notes

- This spec assumes Tickets 1–3 (`crates/` layout, `datamile-domain` / `datamile-stdlib` crate names, and `d.media` / `d.node` DSL simplification) land first so new lock, domain, and documentation work builds on the final naming.
- `EntityRecord` memory guarantees from ADR-0001 remain intact: `raw_json` and `dict_raw` stay serialized strings at rest, with `info` included inside `dict_raw`.
- When this spec is implemented, add **Info** as a defined domain term in `GLOSSARY.md` (contrasting it cleanly against **Tag** and **Object**).

