import { fetchInit, imageUrl } from "../api.ts";
import { sync } from "./sync.svelte.ts";
import { config as globalConfig } from "../config.svelte.ts";
import type { Images, PresetDef, PresetMap, SnapshotWire, WsMessage } from "../types.ts";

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

class CollectionStore {
  revision: number = $state(0);
  media: string[] = $state([]);
  filters: string[] = $state([]);
  orders: string[] = $state([]);
  facets: Record<string, string[]> = $state({});
  actions: string[] = $state([]);
  presets: PresetMap = $state({});
  private snapshotRefresh: Promise<void> | null = null;

  constructor() {
    sync.addEventListener("message", (e: Event) =>
      this.handleMessage((e as CustomEvent<WsMessage>).detail)
    );
  }

  /** Applies one bootstrap snapshot to the shared collection state. */
  applySnapshot(snapshot: SnapshotWire) {
    this.revision = snapshot.revision ?? 0;
    this.media = snapshot.media ?? [];
    this.filters = snapshot.filters ?? [];
    this.orders = snapshot.orders ?? [];
    this.facets = snapshot.facets ?? {};
    this.actions = snapshot.actions ?? [];
    this.presets = snapshot.presets ?? {};
  }

  /**
   * Fetches `GET /api/init` once for a batch of `CONFIG_UPDATE` notices.
   *
   * Several listeners may react to the same notice, so concurrent callers
   * share one request and one applied snapshot.
   */
  refreshSnapshot(): Promise<void> {
    if (this.snapshotRefresh) {
      return this.snapshotRefresh;
    }
    const run = fetchInit()
      .then((snapshot) => this.applySnapshot(snapshot))
      .finally(() => {
        this.snapshotRefresh = null;
      });
    this.snapshotRefresh = run;
    return run;
  }

  handleMessage(json: WsMessage) {
    if (json.type === "INIT") {
      this.applySnapshot(json);
    } else if (json.type === "CONFIG_UPDATE") {
      void this.refreshSnapshot().catch((error) => console.error(error));
    }
  }

  /**
   * The grid derivative URL. `cache: "disk"` makes the one fetch that loads
   * the bitmap also save the derivative on the daemon, so a reload reads the
   * file from disk instead of rendering it again.
   */
  getThumbnailUrl(album: { images?: Images } | null | undefined): string {
    const address = mainImageAddress(album);
    const { size, filter } = thumbnailParams();
    return imageUrl(address, { size, filter, cache: "disk" });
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
