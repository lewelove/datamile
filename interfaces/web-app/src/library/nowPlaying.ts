import type {
  MappedQueueTrack,
  MpdCurrentItem,
  MpdSessionItem,
  OwnerTarget,
  TrackNode,
  ViewTree
} from "../types.ts";
import { tracksOf } from "./tracks.ts";
import { INFO_FIELDS, TAG_FIELDS, infoNumber, infoText, tagText } from "./fields.ts";
import { formatMs, formatSeconds } from "./format.ts";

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

enum FieldOwnership {
  Owned,
  Unowned
}

function entityField(ownership: FieldOwnership, value: string): string {
  return ownership === FieldOwnership.Unowned ? PLACEHOLDER : value;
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
  const ownership =
    player.currentOwners.length === 0 ? FieldOwnership.Unowned : FieldOwnership.Owned;
  return {
    id: player.current?.id ?? null,
    mediaId,
    nodeIndex: index,
    file: player.currentFile,
    title: entityField(ownership, tagText(meta?.tags, TAG_FIELDS.title)),
    artist: entityField(ownership, tagText(meta?.tags, TAG_FIELDS.artist)),
    durationSeconds: player.duration ?? 0
  };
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
  const ownership = item.owners.length === 0 ? FieldOwnership.Unowned : FieldOwnership.Owned;
  const sessionDuration = formatSeconds(item.duration);
  const sessionDurationMs = Math.round((item.duration ?? 0) * 1000);
  const metaDurationMs = infoNumber(meta?.info, INFO_FIELDS.durationMs, -1);
  const hasMetaDuration = metaDurationMs >= 0;
  const durationMs = metaDurationMs > 0 ? metaDurationMs : sessionDurationMs;

  return {
    id: item.id,
    file: item.path,
    isActive: currentId !== null && item.id === currentId,
    trackNo: entityField(ownership, infoText(meta?.info, INFO_FIELDS.trackNumber)),
    discNo: infoNumber(meta?.info, INFO_FIELDS.discNumber, 1),
    duration: hasMetaDuration ? formatMs(metaDurationMs) : sessionDuration,
    durationMs,
    title: entityField(ownership, tagText(meta?.tags, TAG_FIELDS.title)),
    artist: entityField(ownership, tagText(meta?.tags, TAG_FIELDS.artist)),
    albumId: mediaId
  };
}
