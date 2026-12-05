import type { QueueItem } from "../types.ts";

export interface PlayerSnapshot {
  state: string;
  currentMediaId: string | null;
  currentNodeIndex: number | null;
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

    return {
      mediaId: player.currentMediaId,
      nodeIndex: player.currentNodeIndex,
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

  return {
    mediaId: first.media_id ?? null,
    nodeIndex: first.node_index ?? null,
    file: first.file,
    title: first.title ?? "",
    artist: first.artist ?? "",
    durationSeconds: (first.duration_ms ?? 0) / 1000
  };
}
