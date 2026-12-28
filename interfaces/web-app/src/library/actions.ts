import { executeAction } from "../api.ts";
import type { ActionTarget, PathStep, TrackNode } from "../types.ts";
import { tracksOf } from "./tracks.ts";

/** The only Media type this app renders, so every target names it. */
const MEDIA_ALBUM = "album";

/** One target for one entity, or no target when the id is missing. */
export function entityTargets(
  media: string,
  id: string | null | undefined,
  steps: PathStep[] = []
): ActionTarget[] {
  return id ? [{ media, id, steps }] : [];
}

/** One target for one album, or no target when the id is missing. */
export function albumTargets(
  id: string | null | undefined,
  steps: PathStep[] = []
): ActionTarget[] {
  return entityTargets(MEDIA_ALBUM, id, steps);
}

type TrackSource = {
  nodes?: {
    track?: TrackNode[];
    tracks?: TrackNode[];
  };
};

/** The track list and the node key that names it in one album. */
function trackList(album: TrackSource): {
  key: "track" | "tracks";
  tracks: TrackNode[];
} {
  const key = album.nodes?.track !== undefined ? "track" : "tracks";
  const tracks = tracksOf(album).filter((track): track is TrackNode => track !== null);
  return { key, tracks };
}

/** Builds one target for a 0-based track index in the album track list. */
function trackTarget(
  albumId: string,
  tracks: TrackNode[],
  key: "track" | "tracks",
  index: number
): ActionTarget | null {
  if (!Number.isInteger(index) || index < 0 || index >= tracks.length) {
    return null;
  }
  return {
    media: MEDIA_ALBUM,
    id: albumId,
    steps: ["nodes", key, index + 1] as PathStep[]
  };
}

/** One 0-based track target. */
function oneTrackTarget(albumId: string, album: TrackSource, index: number): ActionTarget[] {
  const { key, tracks } = trackList(album);
  const target = trackTarget(albumId, tracks, key, index);
  return target ? [target] : [];
}

/** The fixed Action names the web app calls for playback controls. */
export const PLAYBACK_ACTIONS = {
  playAlbum: "play_album",
  playDisc: "play_disc",
  playTrack: "play_track",
  queueAlbum: "queue_album",
  queueDisc: "queue_disc",
  togglePause: "toggle_pause",
  next: "next",
  previous: "previous",
  jump: "jump"
} as const;

/** The fixed Action names the app calls for its keyboard shortcuts. */
export const SHORTCUT_ACTIONS = {
  config: "open_config_in_terminal",
  terminal: "open_terminal",
  lock: "open_lock",
  folder: "open_folder"
} as const;

/** One declared Action a keyboard shortcut can call. */
export interface ShortcutAction {
  name: string;
  albumTargeted: boolean;
}

interface ShortcutKeyEvent {
  ctrlKey: boolean;
  metaKey: boolean;
  key: string;
  code: string;
}

const CTRL_SHORTCUTS: Record<string, ShortcutAction> = {
  ",": { name: SHORTCUT_ACTIONS.config, albumTargeted: false },
  t: { name: SHORTCUT_ACTIONS.terminal, albumTargeted: true },
  l: { name: SHORTCUT_ACTIONS.lock, albumTargeted: true },
  d: { name: SHORTCUT_ACTIONS.folder, albumTargeted: true }
};

const CTRL_SHORTCUT_CODES: Record<string, string> = {
  Comma: ",",
  KeyT: "t",
  KeyL: "l",
  KeyD: "d"
};

/** One of the playback Actions that handles a whole album target. */
export type AlbumPlaybackAction =
  (typeof PLAYBACK_ACTIONS)["playAlbum"] | (typeof PLAYBACK_ACTIONS)["queueAlbum"];

/** One of the playback Actions that handles an album target and disc option. */
export type DiscPlaybackAction =
  (typeof PLAYBACK_ACTIONS)["playDisc"] | (typeof PLAYBACK_ACTIONS)["queueDisc"];

/** One of the playback Actions that handles a clicked track target. */
export type TrackPlaybackAction = (typeof PLAYBACK_ACTIONS)["playTrack"];

/** One of the playback Actions that controls the player transport. */
export type TransportAction =
  | (typeof PLAYBACK_ACTIONS)["togglePause"]
  | (typeof PLAYBACK_ACTIONS)["next"]
  | (typeof PLAYBACK_ACTIONS)["previous"];

/** Calls an album play or queue Action with one whole album target. */
export async function runAlbumPlaybackAction(
  name: AlbumPlaybackAction,
  albumId: string
): Promise<unknown> {
  return executeAction(name, albumTargets(albumId));
}

/** Calls a disc play or queue Action with one album target and the disc option text. */
export async function runDiscPlaybackAction(
  name: DiscPlaybackAction,
  albumId: string,
  disc: string
): Promise<unknown> {
  return executeAction(name, albumTargets(albumId), [disc]);
}

/** Calls a track play or queue Action with one clicked track target. */
export async function runTrackPlaybackAction(
  name: TrackPlaybackAction,
  albumId: string,
  album: TrackSource,
  index: number
): Promise<unknown> {
  return executeAction(name, oneTrackTarget(albumId, album, index));
}

/**
 * Resolves a ctrl or cmd shortcut to one declared Action.
 *
 * A shortcut runs only when the current snapshot declares its Action. The
 * terminal, lock, and folder shortcuts send the focused or now-playing album
 * target. The config shortcut sends an empty target list.
 */
export function actionShortcut(event: ShortcutKeyEvent, actions: string[]): ShortcutAction | null {
  if (!event.ctrlKey && !event.metaKey) {
    return null;
  }
  const key = event.key.toLowerCase();
  const shortcutKey = CTRL_SHORTCUTS[key] ? key : CTRL_SHORTCUT_CODES[event.code];
  if (!shortcutKey) {
    return null;
  }
  const shortcut = CTRL_SHORTCUTS[shortcutKey];
  if (!shortcut || !actions.includes(shortcut.name)) {
    return null;
  }
  return shortcut;
}

/** Calls one transport Action with an empty target list and null options. */
export async function runTransportAction(name: TransportAction): Promise<unknown> {
  return executeAction(name, [], null);
}

/** Calls `jump` with one queue item id in `options[0]`. */
async function runJumpAction(queueItemId: string | number): Promise<unknown> {
  return executeAction(PLAYBACK_ACTIONS.jump, [], [String(queueItemId)]);
}

/**
 * Calls `jump` for one queue item when the Action is declared and MPD is on.
 * Returns true when the call ran, so a disabled row leaves the player alone.
 */
export async function runQueueRowJump(
  queueItemId: string | number,
  actions: string[],
  hasMpd: boolean
): Promise<boolean> {
  if (!playbackControlsAvailable(actions, hasMpd).jump) {
    return false;
  }
  await runJumpAction(queueItemId);
  return true;
}

/**
 * Posts the Space shortcut to `toggle_pause` when the Action is declared and
 * MPD is on. Returns true when the key went to the Action, so the caller
 * consumes the key event. Any other key returns false.
 */
export function runPlaybackShortcut(code: string, actions: string[], hasMpd: boolean): boolean {
  if (code !== "Space") {
    return false;
  }
  if (!playbackControlsAvailable(actions, hasMpd).togglePause) {
    return false;
  }
  runTransportAction(PLAYBACK_ACTIONS.togglePause).catch((error) => console.error(error));
  return true;
}

/** Whether the snapshot declares each playback Action while MPD is present. */
export function playbackControlsAvailable(
  actions: string[],
  hasMpd: boolean
): {
  playAlbum: boolean;
  playDisc: boolean;
  playTrack: boolean;
  queueAlbum: boolean;
  queueDisc: boolean;
  togglePause: boolean;
  next: boolean;
  previous: boolean;
  jump: boolean;
} {
  const declared = (name: string) => hasMpd && actions.includes(name);
  return {
    playAlbum: declared(PLAYBACK_ACTIONS.playAlbum),
    playDisc: declared(PLAYBACK_ACTIONS.playDisc),
    playTrack: declared(PLAYBACK_ACTIONS.playTrack),
    queueAlbum: declared(PLAYBACK_ACTIONS.queueAlbum),
    queueDisc: declared(PLAYBACK_ACTIONS.queueDisc),
    togglePause: declared(PLAYBACK_ACTIONS.togglePause),
    next: declared(PLAYBACK_ACTIONS.next),
    previous: declared(PLAYBACK_ACTIONS.previous),
    jump: declared(PLAYBACK_ACTIONS.jump)
  };
}
