import type { AlbumLock, TrackNode } from "../types.ts";

/** A tree or lock node that carries a track node list. */
type WithTrackNodes = {
  nodes?: {
    track?: TrackNode[];
    tracks?: TrackNode[];
  };
};

/**
 * Tracks live under `nodes.track` or `nodes.tracks`. Both names are supported
 * on purpose, so neither lock shape is a special case.
 */
export function tracksOf(album: WithTrackNodes | AlbumLock | null | undefined): TrackNode[] {
  return album?.nodes?.track ?? album?.nodes?.tracks ?? [];
}
