import { imageUrl, postView } from "../api.ts";
import {
  actionDescription as resolveActionDescription,
  actionLabel as resolveActionLabel,
  hasAction as actionExists
} from "./actions.ts";
import { sync } from "./sync.svelte.ts";
import { updatePlayerState } from "../modules/player.svelte.ts";
import { config as globalConfig } from "../config.svelte.ts";
import { emptyLogic, entityViewRequest, logicFromMessage, presetsFromMessage } from "./presets.ts";
import type {
  ActionMap,
  AlbumCardItem,
  AlbumDictEntry,
  FullAlbum,
  Images,
  LogicWire,
  PresetMap,
  WsMessage
} from "../types.ts";

const DEFAULT_THUMBNAIL_SIZE = 200;
const DEFAULT_THUMBNAIL_FILTER = "lanczos";

/**
 * The size and filter the album grid asks for.
 *
 * The browser bitmap cache and the daemon disk cache are both keyed by the URL,
 * so the grid and its prewarmer must build the same one.
 */
function thumbnailParams(): { size: number; filter: string } {
  const imageConfig = globalConfig.album_grid.album_card.cover;
  return {
    size: imageConfig.size || DEFAULT_THUMBNAIL_SIZE,
    filter: imageConfig.filter || DEFAULT_THUMBNAIL_FILTER
  };
}

function mainImageAddress(album: { images?: Images } | null | undefined): string {
  return album?.images?.main?.[0]?.address || "";
}

/** The cache key of one entity. */
export function entityKey(media: string, id: string): string {
  return `${media}:${id}`;
}

class CollectionStore {
  dict: Record<string, AlbumDictEntry> = $state({});
  fullAlbumCache: Record<string, FullAlbum> = $state({});
  actions: ActionMap = $state({});
  logic: LogicWire = $state(emptyLogic());
  presets: PresetMap = $state({});

  constructor() {
    sync.addEventListener("message", (e: Event) =>
      this.handleMessage((e as CustomEvent<WsMessage>).detail)
    );
  }

  handleMessage(json: WsMessage) {
    if (json.type === "INIT") {
      this.dict = json.media?.album || {};
      this.fullAlbumCache = {};
      if (json.actions) {
        this.actions = json.actions;
      }
      const logic = logicFromMessage(json);
      if (logic) {
        this.logic = logic;
      }
      const presets = presetsFromMessage(json);
      if (presets) {
        this.presets = presets;
      }
    } else if (json.type === "MEDIA_UPDATED") {
      if (json.removed) {
        for (const id of json.removed) {
          if (!json.updated || !json.updated[id]) {
            if (json.media_type === "album") {
              delete this.dict[id];
            }
            delete this.fullAlbumCache[entityKey(json.media_type, id)];
          }
        }
      }
      if (json.updated) {
        for (const [id, dictEntry] of Object.entries(json.updated)) {
          if (json.media_type === "album") {
            if (dictEntry && Object.keys(dictEntry).length > 0) {
              this.dict[id] = dictEntry;
            } else {
              delete this.dict[id];
            }
          }
          delete this.fullAlbumCache[entityKey(json.media_type, id)];
        }
      }
    } else if (json.type === "LOGIC_UPDATE") {
      this.fullAlbumCache = {};
      if (json.actions) {
        this.actions = json.actions;
      }
      const logic = logicFromMessage(json);
      if (logic) {
        this.logic = logic;
      }
      const presets = presetsFromMessage(json);
      if (presets) {
        this.presets = presets;
      }
    } else if (json.type === "MPD_STATUS") {
      updatePlayerState(json);
    }
  }

  /**
   * The grid derivative URL. `cache: "disk"` makes the one fetch that loads
   * the bitmap also save the derivative on the daemon, so a reload reads the
   * file from disk instead of rendering it again.
   */
  getThumbnailUrl(album: AlbumCardItem | AlbumDictEntry | null | undefined): string {
    const address = mainImageAddress(album);
    const { size, filter } = thumbnailParams();
    return imageUrl(address, { size, filter, cache: "disk" });
  }

  cachedEntity(media: string, id: string): FullAlbum | null {
    return this.fullAlbumCache[entityKey(media, id)] ?? null;
  }

  /** Drops one cached entity after an update or a removal. */
  forgetEntity(media: string, id: string) {
    delete this.fullAlbumCache[entityKey(media, id)];
  }

  /**
   * Reads one whole entity through `POST /api/view` with one empty branch, so
   * the detail view gets the same Lock shape the server indexes.
   */
  async fetchEntity(media: string, id: string): Promise<FullAlbum | null> {
    if (!media || !id) {
      return null;
    }
    const key = entityKey(media, id);
    if (this.fullAlbumCache[key]) {
      return this.fullAlbumCache[key];
    }
    try {
      const response = await postView(entityViewRequest(media, id));
      const row = response.targets[0];
      if (!row?.tree) {
        return null;
      }
      const lock = { [media]: row.tree } as FullAlbum;
      this.fullAlbumCache[key] = lock;
      return lock;
    } catch (err) {
      console.error(err);
    }
    return null;
  }

  /** Interfaces only render a control when the config declares its action. */
  hasAction(name: string): boolean {
    return actionExists(this.actions, name);
  }

  /** The configured label, or `null` so the control shows its own text. */
  actionLabel(name: string): string | null {
    return resolveActionLabel(this.actions, name);
  }

  /** The configured description, or `null`. */
  actionDescription(name: string): string | null {
    return resolveActionDescription(this.actions, name);
  }
}

export const collection = new CollectionStore();
