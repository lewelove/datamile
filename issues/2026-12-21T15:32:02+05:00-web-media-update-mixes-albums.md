# Web collection mixes media types in its album map

- Severity: Must fix
- Area: Web app WebSocket state
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

`CollectionStore` keeps only the album dictionary, but its `MEDIA_UPDATED`
handler applies every media type to that dictionary. A book update or removal
with the same Entity id changes or deletes an album in the grid.

## Evidence

- `interfaces/web-app/src/library/collection.svelte.ts:79` deletes
  `this.dict[id]` for every removed media type.
- `interfaces/web-app/src/library/collection.svelte.ts:89` writes every updated
  media type into `this.dict[id]`.
- `interfaces/web-app/src/library/collection.svelte.ts:50` stores only
  `json.media?.album` in `dict`.

## Additional issue

`fullAlbumCache` is not cleared or reconciled on `INIT` or `LOGIC_UPDATE`.
After a reconnect or config reload, cached detail views can stay stale.

## Fix

Apply `MEDIA_UPDATED` to `dict` only when `json.media_type === "album"`. Keep
cache invalidation keyed by `(media_type, id)`. Clear or reconcile
`fullAlbumCache` when a new `INIT` arrives, and validate entries after a Logic
update.

## Acceptance criteria

- Removing or updating a non-album Entity does not change the album grid.
- Removing or updating an album still updates the album grid.
- A reconnect with a new `INIT` does not keep stale full album entries.
- A bun test covers a non-album `MEDIA_UPDATED` frame.
