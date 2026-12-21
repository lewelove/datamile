# Queue track panel reads the wrong cache key

- Severity: Must fix
- Area: Web app queue view
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

`TrackPanel.svelte` looks up the full album cache with the bare Entity id.
The cache stores entries under `album:<id>`, so the lookup always misses.
Lyrics and full track metadata never appear in the queue view.

## Evidence

- `interfaces/web-app/src/modules/QueueView/TrackPanel.svelte:16` uses
  `collection.fullAlbumCache[activeId]`.
- `interfaces/web-app/src/library/collection.svelte.ts:123` uses
  `entityKey(media, id)`, which returns `album:<id>`.

## Fix

Use `collection.cachedEntity("album", activeId)` instead of indexing the raw
cache map. Remove any other direct `fullAlbumCache[...]` reads that use a bare
id.

## Acceptance criteria

- The queue view finds the full album for the playing Entity.
- Lyrics and full track metadata render in the queue view.
- A bun test covers the cache lookup or the track panel state.
