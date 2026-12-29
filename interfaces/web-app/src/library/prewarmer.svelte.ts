import { collection } from "./collection.svelte.ts";
import { targetKey } from "./presets.ts";
import { sync } from "./sync.svelte.ts";
import { view } from "./view.svelte.ts";
import type { ViewTarget, WsMessage } from "../types.ts";

const CONCURRENCY_LIMIT = 6;

class Prewarmer {
  private pinnedTextures: Map<string, ImageBitmap> = new Map();
  private validUrls = new Set<string>();
  private inFlight = new Set<string>();
  private failedUrls = new Set<string>();

  constructor() {
    this.reset();
    sync.addEventListener("message", (e: Event) => {
      const json = (e as CustomEvent<WsMessage>).detail;
      if (
        json.type === "INIT" ||
        json.type === "CONFIG_UPDATE" ||
        json.type === "VIEW" ||
        json.type === "VIEW_DELTA" ||
        json.type === "MEDIA_UPDATE"
      ) {
        this.pruneTextures();
        this.orchestrate();
      }
    });
  }

  /**
   * The cover URLs to warm, with grid targets first in grid order and then the
   * remaining targets from covers in target order.
   */
  orderedUrls(): string[] {
    const urls: string[] = [];
    const seenTargets: string[] = [];
    const addTarget = (target: ViewTarget) => {
      const key = targetKey(target.media, target.id);
      if (seenTargets.includes(key)) {
        return;
      }
      seenTargets.push(key);
      const tree = view.entityTree(target.media, target.id);
      const url = tree ? collection.thumbnailUrl(tree) : "";
      if (url) {
        urls.push(url);
      }
    };

    for (const target of view.gridDocument.targets) {
      addTarget(target);
    }
    for (const target of view.coversDocument.targets) {
      addTarget(target);
    }
    return urls;
  }

  pruneTextures() {
    this.validUrls.clear();
    for (const url of this.orderedUrls()) {
      this.validUrls.add(url);
    }

    // A thumbnail that failed earlier — cold cache, or a request that raced a
    // render in progress — must be retried after the dictionary changes.
    // Otherwise it stays blank for the rest of the session.
    this.failedUrls.clear();

    this.pinnedTextures.forEach((bitmap, url) => {
      if (!this.validUrls.has(url)) {
        if (bitmap && typeof bitmap.close === "function") {
          bitmap.close();
        }
        this.pinnedTextures.delete(url);
      }
    });
  }

  /** The pinned bitmap for one URL, when it is warm. */
  texture(url: string): ImageBitmap | undefined {
    return this.pinnedTextures.get(url);
  }

  /** Clears the pinned textures and starts from the given entries. */
  reset(textures: ReadonlyArray<readonly [string, ImageBitmap]> = []) {
    for (const bitmap of this.pinnedTextures.values()) {
      if (bitmap && typeof bitmap.close === "function") {
        bitmap.close();
      }
    }
    this.pinnedTextures = new Map(textures);
    this.validUrls.clear();
    this.inFlight.clear();
    this.failedUrls.clear();
  }

  async loadNow(url: string) {
    if (
      !url ||
      this.pinnedTextures.has(url) ||
      this.inFlight.has(url) ||
      this.failedUrls.has(url)
    ) {
      return;
    }

    this.inFlight.add(url);
    try {
      const bitmap = await this.fetchBitmap(url);
      if (bitmap) {
        this.pin(url, bitmap);
      }
    } catch {
      this.failedUrls.add(url);
    }
    this.inFlight.delete(url);
  }

  private async fetchBitmap(url: string): Promise<ImageBitmap | null> {
    const res = await fetch(url);
    if (!res.ok) {
      throw new Error("Failed to load");
    }
    const blob = await res.blob();
    return await createImageBitmap(blob, {
      premultiplyAlpha: "none",
      colorSpaceConversion: "default"
    });
  }

  private pin(url: string, bitmap: ImageBitmap) {
    if (!this.validUrls.has(url)) {
      if (bitmap && typeof bitmap.close === "function") {
        bitmap.close();
      }
      return;
    }
    this.pinnedTextures.set(url, bitmap);
  }

  async orchestrate() {
    const queue = this.orderedUrls();

    const processor = async () => {
      while (queue.length > 0) {
        const url = queue.shift();
        if (url) {
          await this.loadNow(url);
        }
      }
    };

    const workers = Array.from({ length: CONCURRENCY_LIMIT }, () => processor());
    await Promise.all(workers);
  }
}

export const prewarmer = new Prewarmer();
