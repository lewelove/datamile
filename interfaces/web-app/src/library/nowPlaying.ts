import type {
  MappedQueueTrack,
  MpdCurrentItem,
  MpdSessionItem,
  OwnerTarget,
  TrackNode,
  ViewTree
} from "../types.ts";
import { tracksOf } from "./tracks.ts";

export const PLACEHOLDER = "—";

export interface PlayerSnapshot {
  state: string;
  hasSessionFrame: boolean;
  currentOwners: OwnerTarget[];
  currentFile: string | null;
  current: MpdCurrentItem | null;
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

function albumTrack(
  owners: OwnerTarget[] | undefined,
  treeOf: (media: string, id: string) => ViewTree | null
): { mediaId: string | null; nodeIndex: number | null; meta: TrackNode | null } {
  const { mediaId, nodeIndex: index } = albumTarget(owners);
  const tree = mediaId ? treeOf("album", mediaId) : null;
  const meta = tree && index !== null ? (tracksOf(tree)[index] ?? null) : null;
  return { mediaId, nodeIndex: index, meta };
}

function entityField<T extends string | number>(
  unowned: boolean,
  value: T | undefined
): T | string {
  if (unowned) {
    return PLACEHOLDER;
  }
  return value ?? "";
}

/** The track the queue view shows from the current session item. */
export function displayedItem(
  player: PlayerSnapshot,
  treeOf: (media: string, id: string) => ViewTree | null
): DisplayedItem | null {
  if (!player.hasSessionFrame || !player.currentFile) {
    return null;
  }

  const { mediaId, nodeIndex: index, meta } = albumTrack(player.currentOwners, treeOf);
  const unowned = player.currentOwners.length === 0;
  return {
    id: player.current?.id ?? null,
    mediaId,
    nodeIndex: index,
    file: player.currentFile,
    title: entityField(unowned, meta?.tags?.title),
    artist: entityField(unowned, meta?.tags?.artist),
    durationSeconds: player.duration ?? 0
  };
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
 * An item with an empty `owners` list shows the placeholder in each Entity
 * display field. An owned item reads those fields from its album tree and
 * keeps an empty field when the tree or tag is absent. Every item keeps its
 * row and its session duration.
 */
export function queueTrack(
  item: MpdSessionItem,
  currentId: number | null,
  treeOf: (media: string, id: string) => ViewTree | null
): MappedQueueTrack {
  const { mediaId, meta } = albumTrack(item.owners, treeOf);
  const unowned = item.owners.length === 0;
  const sessionDuration = formatSeconds(item.duration);
  const sessionDurationMs = Math.round((item.duration ?? 0) * 1000);
  const metaDurationMs = Number(meta?.objects?.info?.duration_milliseconds);
  const durationMs =
    Number.isFinite(metaDurationMs) && metaDurationMs > 0 ? metaDurationMs : sessionDurationMs;

  return {
    id: item.id,
    file: item.path,
    isActive: currentId !== null && item.id === currentId,
    trackNo: entityField(unowned, meta?.tags?.tracknumber),
    discNo: meta ? Number(meta.tags?.discnumber ?? 1) : 1,
    duration: meta?.objects?.info?.duration_formatted ?? sessionDuration,
    durationMs,
    title: entityField(unowned, meta?.tags?.title),
    artist: entityField(unowned, meta?.tags?.artist),
    albumId: mediaId
  };
}
