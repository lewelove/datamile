import { beforeEach, expect, test } from "bun:test";
import { ViewState } from "../../src/library/view.svelte.ts";
import { resetCollection, resetNavigation, resetPlayer, resetSync } from "../support/app-state.ts";
import type { ViewTree, WsMessage } from "../../src/types.ts";

function albumTree(title: string): ViewTree {
  return {
    id: "album-a",
    location: { kind: "dir", path: "/music/album-a" },
    tags: { album: title, albumartist: "Artist" },
    images: {
      main: [
        {
          address: `cover-${title}`,
          width: 1,
          height: 1,
          source: { file: { path: `/music/album-a/cover.png`, byte_size: 1, mtime: 1 } }
        }
      ]
    }
  };
}

function initMessage(): WsMessage {
  return {
    type: "INIT",
    revision: 1,
    media: ["album"],
    filters: [],
    orders: [],
    facets: {},
    presets: {},
    actions: []
  };
}

beforeEach(() => {
  resetCollection();
  resetNavigation();
  resetPlayer();
  resetSync();
});

// Client-runes compilation runs Svelte's derived mutation guard. A summary map
// written inside derived throws state_unsafe_mutation on the first read and
// leaves cover warming and the queue without Entity data.
test("reads updated summary trees under the client rune runtime", async () => {
  const view = new ViewState(() => null);
  const target = { media: "album", id: "album-a" };

  await view.handleMessage(initMessage());
  await view.handleMessage({
    type: "VIEW",
    view: "queue",
    targets: [target],
    trees: { album: { "album-a": albumTree("Album A") } }
  });
  expect(view.entityTree("album", "album-a")?.tags?.album).toBe("Album A");

  await view.handleMessage({
    type: "VIEW_DELTA",
    view: "queue",
    trees: { album: { "album-a": albumTree("Album B") } }
  });
  expect(view.entityTree("album", "album-a")?.tags?.album).toBe("Album B");
});
