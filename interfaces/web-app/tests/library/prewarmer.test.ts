import { beforeEach, describe, expect, test } from "bun:test";
import { collection } from "../../src/library/collection.svelte.ts";
import { prewarmer } from "../../src/library/prewarmer.svelte.ts";
import { view } from "../../src/library/view.svelte.ts";
import type { ViewTree } from "../../src/types.ts";

const VIEW_IDS = ["grid", "focus", "queue", "covers"];

function imageTree(address: string, album?: string): ViewTree {
  return {
    ...(album ? { tags: { album } } : {}),
    images: {
      main: [
        {
          address,
          width: 1,
          height: 1,
          source: { file: { path: `/covers/${address}.png`, byte_size: 1, mtime: 1 } }
        }
      ]
    }
  };
}

function thumbnail(address: string): string {
  return collection.thumbnailUrl(imageTree(address));
}

async function resetViews() {
  for (const viewId of VIEW_IDS) {
    await view.handleMessage({ type: "VIEW", view: viewId, targets: [] });
  }
}

beforeEach(async () => {
  await resetViews();
  prewarmer.reset();
});

describe("prewarmer order", () => {
  // Grid targets warm first in grid order, then the remaining covers targets.
  test("puts grid targets before remaining covers and drops stale covers", async () => {
    const targetA = { media: "album", id: "A" };
    const targetB = { media: "album", id: "B" };
    const targetC = { media: "album", id: "C" };
    const targetD = { media: "album", id: "D" };

    await view.handleMessage({
      type: "VIEW",
      view: "grid",
      targets: [targetA, targetB],
      trees: {
        album: {
          A: imageTree("grid-a", "A"),
          B: imageTree("grid-b", "B")
        }
      }
    });
    await view.handleMessage({
      type: "VIEW",
      view: "covers",
      targets: [targetB, targetC, targetD],
      trees: {
        album: {
          B: imageTree("cover-b"),
          C: imageTree("cover-c"),
          D: imageTree("cover-d")
        }
      }
    });

    expect(prewarmer.orderedUrls()).toEqual([
      thumbnail("grid-a"),
      thumbnail("grid-b"),
      thumbnail("cover-c"),
      thumbnail("cover-d")
    ]);

    await view.handleMessage({
      type: "VIEW",
      view: "grid",
      targets: [targetB, targetA],
      trees: {
        album: {
          A: imageTree("grid-a", "A"),
          B: imageTree("grid-b", "B")
        }
      }
    });
    expect(prewarmer.orderedUrls()).toEqual([
      thumbnail("grid-b"),
      thumbnail("grid-a"),
      thumbnail("cover-c"),
      thumbnail("cover-d")
    ]);

    let closed = false;
    const stale = thumbnail("cover-c");
    prewarmer.reset([
      [
        stale,
        {
          close: () => {
            closed = true;
          }
        } as unknown as ImageBitmap
      ]
    ]);
    expect(prewarmer.texture(stale)).toBeDefined();

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "covers",
      trees: {
        album: {
          C: null,
          D: imageTree("cover-new-d")
        }
      }
    });
    prewarmer.pruneTextures();

    expect(prewarmer.orderedUrls()).toEqual([
      thumbnail("grid-b"),
      thumbnail("grid-a"),
      thumbnail("cover-new-d")
    ]);
    expect(closed).toBe(true);
    expect(prewarmer.texture(stale)).toBeUndefined();
  });
});
