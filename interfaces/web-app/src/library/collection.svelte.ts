import { imageUrl, postView } from "../api.ts";
import { sync } from "./sync.svelte.ts";
import { updatePlayerState } from "../modules/player.svelte.ts";
import { config as globalConfig } from "../config.svelte.ts";
import { entityViewRequest } from "./presets.ts";
import type {
  AlbumCardItem,
  AlbumDictEntry,
  AlbumObjects,
  FullAlbum,
  Images,
  PresetDef,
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
  /** Entity surfaces kept current by `MEDIA_UPDATED` frames. */
  dict: Record<string, AlbumDictEntry> = $state({});
  fullAlbumCache: Record<string, FullAlbum> = $state({});

  revision: number = $state(0);
  media: string[] = $state([]);
  filters: string[] = $state([]);
  orders: string[] = $state([]);
  facets: Record<string, string[]> = $state({});
  actions: string[] = $state([]);
  presets: PresetMap = $state({});

  constructor() {
    sync.addEventListener("message", (e: Event) =>
      this.handleMessage((e as CustomEvent<WsMessage>).detail)
    );
  }

  private applySnapshot(json: Extract<WsMessage, { type: "INIT" | "LOGIC_UPDATE" }>) {
    this.revision = json.revision ?? 0;
    this.media = json.media ?? [];
    this.filters = json.filters ?? [];
    this.orders = json.orders ?? [];
    this.facets = json.facets ?? {};
    this.actions = json.actions ?? [];
    this.presets = json.presets ?? {};
    this.fullAlbumCache = {};
  }

  handleMessage(json: WsMessage) {
    if (json.type === "INIT") {
      this.dict = {};
      this.applySnapshot(json);
    } else if (json.type === "LOGIC_UPDATE") {
      this.applySnapshot(json);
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

  /** Keeps album summaries from a View response for queue and prewarm views. */
  rememberCards(cards: AlbumCardItem[]) {
    for (const card of cards) {
      if (card.media === "album") {
        this.dict[card.id] = {
          id: card.id,
          tags: card.tags,
          objects: card.objects as AlbumObjects | undefined,
          images: card.images
        };
      }
    }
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
      const tree = response.trees?.[media]?.[id];
      if (!tree) {
        return null;
      }
      const lock = { [media]: tree } as FullAlbum;
      this.fullAlbumCache[key] = lock;
      if (media === "album") {
        this.dict[id] = {
          id,
          tags: tree.tags,
          objects: tree.objects as AlbumObjects | undefined,
          images: tree.images
        };
      }
      return lock;
    } catch (err) {
      console.error(err);
    }
    return null;
  }

  /** Interfaces render a control only when the config declares its Action. */
  hasAction(name: string): boolean {
    return this.actions.includes(name);
  }

  private actionPreset(name: string): PresetDef | null {
    for (const def of Object.values(this.presets.action ?? {})) {
      if (def.action === name) {
        return def;
      }
    }
    return null;
  }

  /** The Action Preset label, or `null` so the control shows its own text. */
  actionLabel(name: string): string | null {
    return this.actionPreset(name)?.label ?? null;
  }

  /** The Action Preset description, or `null`. */
  actionDescription(name: string): string | null {
    return this.actionPreset(name)?.description ?? null;
  }
}

export const collection = new CollectionStore();
