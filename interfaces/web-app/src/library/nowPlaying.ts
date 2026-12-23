import type { MappedQueueTrack, OwnerTarget, QueueItem, ViewTree } from "../types.ts";
import { tracksOf } from "./tracks.ts";

export interface PlayerSnapshot {
  state: string;
  currentOwners: OwnerTarget[];
  currentFile: string | null;
  title: string;
  artist: string;
  duration: number;
  queue: QueueItem[];
}

export interface DisplayedItem {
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

/**
 * The track the queue view shows.
 *
 * MPD clears its current song when the queue ends. A stopped player then shows
 * the first queue entry, which is the track that `play` starts. A playing track
 * with no album stays the displayed track, so the queue cannot hide a missing
 * album.
 */
export function displayedItem(player: PlayerSnapshot): DisplayedItem | null {
  if (player.state !== "stop") {
    if (!player.currentFile) {
      return null;
    }

    const { mediaId, nodeIndex: index } = albumTarget(player.currentOwners);
    return {
      mediaId,
      nodeIndex: index,
      file: player.currentFile,
      title: player.title,
      artist: player.artist,
      durationSeconds: player.duration
    };
  }

  const first = player.queue[0];
  if (!first) {
    return null;
  }

  const { mediaId, nodeIndex: index } = albumTarget(first.owners);
  return {
    mediaId,
    nodeIndex: index,
    file: first.file,
    title: first.title ?? "",
    artist: first.artist ?? "",
    durationSeconds: 0
  };
}

/**
 * Maps one queue item to its track row.
 *
 * The album owner's tree supplies track tags and duration. An item without an
 * album owner or without a matching tree keeps its playback fields.
 */
export function queueTrack(
  item: QueueItem,
  currentFile: string | null,
  treeOf: (media: string, id: string) => ViewTree | null
): MappedQueueTrack {
  const { mediaId, nodeIndex: index } = albumTarget(item.owners);
  const tree = mediaId ? treeOf("album", mediaId) : null;
  const meta = tree && index !== null ? (tracksOf(tree)[index] ?? null) : null;

  return {
    id: item.id,
    file: item.file,
    isActive: item.file === currentFile,
    trackNo: meta ? (meta.tags?.tracknumber ?? "#") : "#",
    discNo: meta ? Number(meta.tags?.discnumber ?? 1) : 1,
    duration: meta ? (meta.objects?.info?.duration_formatted ?? "") : "",
    durationMs: meta ? Number(meta.objects?.info?.duration_milliseconds ?? 0) : 0,
    title: meta ? (meta.tags?.title ?? "") : item.title || item.file,
    artist: meta ? (meta.tags?.artist ?? "") : item.artist || "",
    albumId: mediaId
  };
}
