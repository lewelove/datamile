import type { MappedQueueTrack, MpdSessionItem, OwnerTarget, ViewTree } from "../types.ts";
import { tracksOf } from "./tracks.ts";

export interface PlayerSnapshot {
  state: string;
  currentOwners: OwnerTarget[];
  currentFile: string | null;
  title: string;
  artist: string;
  duration: number | null;
  queue: MpdSessionItem[];
}

export interface DisplayedItem {
  id: number | null;
  mediaId: string | null;
  nodeIndex: number | null;
  file: string;
  title: string;
  artist: string;
  durationSeconds: number;
}

/** The album owner of a list of owners, when one exists. */
export function albumOwner(owners?: OwnerTarget[]): OwnerTarget | null {
  return owners?.find((owner) => owner.media === "album") ?? null;
}

// A Node owner's steps are ["nodes", <node name>, <1-based index>].
const NODE_STEPS_KEY = "nodes";
const NODE_STEPS_INDEX = 2;

/** The 0-based track index named by a Node owner's steps, when it names one. */
export function nodeIndex(owner: OwnerTarget | null): number | null {
  const steps = owner?.steps;
  if (!steps || steps.length <= NODE_STEPS_INDEX || steps[0] !== NODE_STEPS_KEY) {
    return null;
  }
  const index = steps[NODE_STEPS_INDEX];
  return typeof index === "number" ? index - 1 : null;
}

/** The album id and track index one owner list names. */
export function albumTarget(owners?: OwnerTarget[]): {
  mediaId: string | null;
  nodeIndex: number | null;
} {
  const owner = albumOwner(owners);
  return { mediaId: owner?.id ?? null, nodeIndex: nodeIndex(owner) };
}

/** The track the queue view shows from the current session item. */
export function displayedItem(player: PlayerSnapshot): DisplayedItem | null {
  if (!player.currentFile) {
    return null;
  }

  const { mediaId, nodeIndex: index } = albumTarget(player.currentOwners);
  return {
    id: null,
    mediaId,
    nodeIndex: index,
    file: player.currentFile,
    title: player.title,
    artist: player.artist,
    durationSeconds: player.duration ?? 0
  };
}

/** The first value of one MPD tag, or an empty string when absent. */
export function firstTag(tags: Record<string, string[]> | undefined, name: string): string {
  return tags?.[name]?.[0] ?? "";
}

function formatSeconds(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) {
    return "";
  }
  const total = Math.floor(seconds);
  const minutes = Math.floor(total / 60);
  const rest = total % 60;
  return `${minutes}:${String(rest).padStart(2, "0")}`;
}

/**
 * Maps one queue item to its track row.
 *
 * The album owner's tree supplies track tags and duration. An item without an
 * album owner or without a matching tree keeps its session tags and duration.
 */
export function queueTrack(
  item: MpdSessionItem,
  currentId: number | null,
  treeOf: (media: string, id: string) => ViewTree | null
): MappedQueueTrack {
  const { mediaId, nodeIndex: index } = albumTarget(item.owners);
  const tree = mediaId ? treeOf("album", mediaId) : null;
  const meta = tree && index !== null ? (tracksOf(tree)[index] ?? null) : null;
  const fallbackTitle = firstTag(item.tags, "Title") || item.path;
  const fallbackArtist = firstTag(item.tags, "Artist");

  return {
    id: item.id,
    file: item.path,
    isActive: currentId !== null && item.id === currentId,
    trackNo: meta ? (meta.tags?.tracknumber ?? "#") : "#",
    discNo: meta ? Number(meta.tags?.discnumber ?? 1) : 1,
    duration: meta ? (meta.objects?.info?.duration_formatted ?? "") : formatSeconds(item.duration),
    durationMs: meta
      ? Number(meta.objects?.info?.duration_milliseconds ?? 0)
      : Math.round((item.duration ?? 0) * 1000),
    title: meta ? (meta.tags?.title ?? "") : fallbackTitle,
    artist: meta ? (meta.tags?.artist ?? "") : fallbackArtist,
    albumId: mediaId
  };
}
