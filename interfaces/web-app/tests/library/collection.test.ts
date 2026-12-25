import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { collection } from "../../src/library/collection.svelte.ts";
import { resetCollection } from "../support/app-state.ts";

const originalFetch = globalThis.fetch;

function snapshot(revision: number, extra: Partial<Record<string, unknown>> = {}) {
  return {
    revision,
    media: ["album"],
    filters: ["owned"],
    orders: ["alpha"],
    facets: { genre: ["Jazz", "Rock"] },
    presets: {},
    actions: ["play"],
    ...extra
  };
}

beforeEach(() => {
  resetCollection();
});

afterEach(() => {
  globalThis.fetch = originalFetch;
});

describe("snapshot frames", () => {
  // INIT carries the declared snapshot fields, not entity data.
  test("loads the snapshot sections from INIT", () => {
    collection.handleMessage({
      type: "INIT",
      ...snapshot(3, {
        media: ["album", "book"],
        presets: { action: { play: { label: "Play", action: "play" } } }
      })
    });

    expect(collection.snapshot.revision).toBe(3);
    expect(collection.snapshot.media).toEqual(["album", "book"]);
    expect(collection.snapshot.filters).toEqual(["owned"]);
    expect(collection.snapshot.orders).toEqual(["alpha"]);
    expect(collection.snapshot.facets).toEqual({ genre: ["Jazz", "Rock"] });
    expect(collection.snapshot.actions).toEqual(["play"]);
    expect(collection.snapshot.presets.action.play.action).toBe("play");
  });

  // One CONFIG_UPDATE fetches /api/init once even when several listeners react.
  test("refreshes the snapshot once from GET /api/init", async () => {
    let calls = 0;
    const urls: string[] = [];
    globalThis.fetch = (async (url: string | URL | Request) => {
      calls += 1;
      urls.push(String(url));
      return new Response(JSON.stringify(snapshot(4, { filters: ["owned", "recent"] })), {
        status: 200
      });
    }) as typeof fetch;

    collection.handleMessage({ type: "CONFIG_UPDATE", revision: 4 });
    await collection.refreshSnapshot();

    expect(calls).toBe(1);
    expect(urls).toEqual(["/api/init"]);
    expect(collection.snapshot.revision).toBe(4);
    expect(collection.snapshot.filters).toEqual(["owned", "recent"]);
  });
});

describe("action labels from Presets", () => {
  // Action text lives in an action Preset whose action names a declared Action.
  test("reads label and description from the action Preset", () => {
    collection.applySnapshot({
      revision: 0,
      media: [],
      filters: [],
      orders: [],
      facets: {},
      actions: ["play", "bare"],
      presets: {
        action: {
          play: {
            label: "Play",
            description: "Replace the queue",
            action: "play"
          },
          bare_action: { action: "bare" }
        }
      }
    });

    expect(collection.hasAction("play")).toBe(true);
    expect(collection.hasAction("missing")).toBe(false);
    expect(collection.actionLabel("play")).toBe("Play");
    expect(collection.actionDescription("play")).toBe("Replace the queue");
    expect(collection.actionLabel("bare")).toBeNull();
    expect(collection.actionDescription("missing")).toBeNull();
  });
});
