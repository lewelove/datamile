import { beforeEach, describe, expect, test } from "bun:test";
import { collection } from "./collection.svelte.ts";
import type { FullAlbum } from "../types.ts";

const album = { id: "A", tags: { album: "A" } };

const fullAlbum: FullAlbum = {
  album: {
    id: "A",
    location: { kind: "dir", path: "/music/A" },
    tags: { album: "A" },
    objects: {},
    images: {},
    nodes: { track: [] }
  }
};

beforeEach(() => {
  collection.dict = {};
  collection.fullAlbumCache = {};
  collection.revision = 0;
  collection.media = [];
  collection.filters = [];
  collection.orders = [];
  collection.facets = {};
  collection.actions = [];
  collection.presets = {};
});

describe("snapshot frames", () => {
  // INIT carries the declared snapshot fields, not entity data.
  test("loads the snapshot sections from INIT", () => {
    collection.dict = { A: album };

    collection.handleMessage({
      type: "INIT",
      revision: 3,
      media: ["album", "book"],
      filters: ["owned"],
      orders: ["alpha"],
      facets: { genre: ["Jazz", "Rock"] },
      presets: { action: { play: { label: "Play", action: "play" } } },
      actions: ["play"],
      ui_state: { sidebarWidth: 300 }
    });

    expect(collection.revision).toBe(3);
    expect(collection.media).toEqual(["album", "book"]);
    expect(collection.filters).toEqual(["owned"]);
    expect(collection.orders).toEqual(["alpha"]);
    expect(collection.facets).toEqual({ genre: ["Jazz", "Rock"] });
    expect(collection.actions).toEqual(["play"]);
    expect(collection.presets.action.play.action).toBe("play");
    expect(collection.dict).toEqual({});
    expect(collection.cachedEntity("album", "A")).toBeNull();
  });

  // A config update replaces the snapshot sections and clears cached entities.
  test("replaces snapshot fields from LOGIC_UPDATE", () => {
    collection.fullAlbumCache["album:A"] = fullAlbum;
    collection.handleMessage({
      type: "LOGIC_UPDATE",
      revision: 4,
      media: ["album"],
      filters: ["owned", "recent"],
      orders: ["alpha"],
      facets: { genre: ["Jazz"] },
      presets: { order: { az: { label: "A-Z", sequence: { order: "alpha" } } } },
      actions: ["play"],
      ui_state: {}
    });

    expect(collection.revision).toBe(4);
    expect(collection.filters).toEqual(["owned", "recent"]);
    expect(collection.facets).toEqual({ genre: ["Jazz"] });
    expect(collection.presets.order.az.label).toBe("A-Z");
    expect(collection.cachedEntity("album", "A")).toBeNull();
  });
});

describe("media updates", () => {
  // The album dictionary only holds album updates, never another Media type.
  test("a non-album update leaves the album dictionary alone", () => {
    collection.dict = { A: album };

    collection.handleMessage({
      type: "MEDIA_UPDATED",
      media_type: "book",
      removed: ["A"]
    });
    expect(collection.dict.A).toEqual(album);

    collection.handleMessage({
      type: "MEDIA_UPDATED",
      media_type: "book",
      updated: { A: { id: "A", tags: { album: "Book" } } }
    });
    expect(collection.dict.A).toEqual(album);
  });

  // Album updates still change the dictionary in both directions.
  test("an album update changes the album dictionary", () => {
    collection.dict = { A: album };

    collection.handleMessage({
      type: "MEDIA_UPDATED",
      media_type: "album",
      updated: { A: { id: "A", tags: { album: "Changed" } } }
    });
    expect(collection.dict.A?.tags?.album).toBe("Changed");

    collection.handleMessage({
      type: "MEDIA_UPDATED",
      media_type: "album",
      removed: ["A"]
    });
    expect(collection.dict.A).toBeUndefined();
  });
});

describe("action labels from Presets", () => {
  // Action text lives in an action Preset whose action names a declared Action.
  test("reads label and description from the action Preset", () => {
    collection.actions = ["play", "bare"];
    collection.presets = {
      action: {
        play: {
          label: "Play",
          description: "Replace the queue",
          action: "play"
        },
        bare_action: { action: "bare" }
      }
    };

    expect(collection.hasAction("play")).toBe(true);
    expect(collection.hasAction("missing")).toBe(false);
    expect(collection.actionLabel("play")).toBe("Play");
    expect(collection.actionDescription("play")).toBe("Replace the queue");
    expect(collection.actionLabel("bare")).toBeNull();
    expect(collection.actionDescription("missing")).toBeNull();
  });
});

describe("single entity View read", () => {
  // One detail read posts the target predicate and one empty branch, then
  // unwraps the tree keyed by Media type and Entity id.
  test("fetchEntity posts a View request and unwraps trees", async () => {
    const posted: { url: string; body: unknown }[] = [];
    const original = globalThis.fetch;
    globalThis.fetch = (async (url: string | URL | Request, init?: RequestInit) => {
      posted.push({ url: String(url), body: JSON.parse(String(init?.body)) });
      return new Response(
        JSON.stringify({
          targets: [{ media: "album", id: "A" }],
          trees: {
            album: {
              A: { id: "A", tags: { album: "A" }, objects: {}, images: {} }
            }
          }
        }),
        { status: 200 }
      );
    }) as typeof fetch;

    try {
      const result = await collection.fetchEntity("album", "A");
      expect(posted).toEqual([
        {
          url: "/api/view",
          body: {
            predicate: { media: "album", id: "A" },
            branches: [[]]
          }
        }
      ]);
      expect(result?.album?.tags?.album).toBe("A");
      expect(collection.cachedEntity("album", "A")).toEqual(result);
    } finally {
      globalThis.fetch = original;
    }
  });
});
