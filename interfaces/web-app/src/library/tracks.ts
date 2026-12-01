import type { AlbumLock, TrackNode } from "../types.ts";

/**
 * Tracks live under `nodes.track` or `nodes.tracks`. Both names are supported
 * on purpose, so neither lock shape is a special case.
 */
export function tracksOf(album: AlbumLock | null | undefined): TrackNode[] {
  return album?.nodes?.track ?? album?.nodes?.tracks ?? [];
}
