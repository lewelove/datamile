import type { AlbumLock, TrackNode } from "../types.ts";
import { INFO_FIELDS, infoText, numberValue } from "./fields.ts";

/** A tree or lock node that carries a track node list. */
type WithTrackNodes = {
  nodes?: Record<string, (TrackNode | null)[] | null | undefined> | null;
};

/**
 * Tracks live under `nodes.track` or `nodes.tracks`. Both names are supported
 * on purpose, so neither lock shape is a special case. A projected array keeps
 * its positions, so a missing item stays `null`.
 */
export function tracksOf(
  album: WithTrackNodes | AlbumLock | null | undefined
): (TrackNode | null)[] {
  const nodes = album?.nodes;
  return nodes?.track ?? nodes?.tracks ?? [];
}

/** The disc number of one track from its info, or `1` when absent. */
export function trackDiscNumber(track: TrackNode | null | undefined): number {
  return numberValue(trackDiscOption(track), 1);
}

/** The disc option text of one track from its info, or `"1"` when absent. */
export function trackDiscOption(track: TrackNode | null | undefined): string {
  return infoText(track?.info, INFO_FIELDS.discNumber) || "1";
}
