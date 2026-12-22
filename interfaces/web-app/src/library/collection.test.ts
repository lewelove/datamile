import { beforeEach, describe, expect, test } from "bun:test";
import { collection } from "./collection.svelte.ts";
import type { FullAlbum } from "../types.ts";

const album = { id: "A", tags: { album: "A" } };
const book = { id: "A", tags: {} };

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
  collection.actions = {};
  collection.logic = { filters: {}, groupers: {}, orders: {} };
  collection.presets = {};
});

describe("media updates", () => {
  // The album grid only holds albums. A book update with the same id must not
  // change or remove an album entry.
  test("a non-album update leaves the album dictionary alone", () => {
    collection.handleMessage({
      type: "INIT",
      media: { album: { A: album }, book: { A: book } }
    });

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

  // Album updates still change the grid in both directions.
  test("an album update changes the album dictionary", () => {
    collection.handleMessage({ type: "INIT", media: { album: { A: album } } });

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

describe("full album cache", () => {
  // A new INIT replaces the collection, so old detail views must not survive.
  test("a new INIT clears cached full albums", () => {
    collection.fullAlbumCache["album:A"] = fullAlbum;

    collection.handleMessage({ type: "INIT", media: { album: { A: album } } });

    expect(collection.cachedEntity("album", "A")).toBeNull();
  });

  // A logic update can follow a reload or reset. Cached detail views are
  // invalidated so the next open reads the new state.
  test("a logic update clears cached full albums", () => {
    collection.fullAlbumCache["album:A"] = fullAlbum;

    collection.handleMessage({
      type: "LOGIC_UPDATE",
      logic: { filters: {}, groupers: {}, orders: {} }
    });

    expect(collection.cachedEntity("album", "A")).toBeNull();
  });
});
