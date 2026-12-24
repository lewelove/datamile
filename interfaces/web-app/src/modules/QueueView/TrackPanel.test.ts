import { expect, test } from "bun:test";
import { render } from "svelte/server";
import TrackPanel from "./TrackPanel.svelte";
import { view } from "../../library/view.svelte.ts";
import { applySession, player } from "../player.svelte.ts";
import type { ViewTree } from "../../types.ts";

test("the queue track panel shows the full album track", async () => {
  applySession(
    {
      state: "playing",
      volume: 80,
      repeat: false,
      random: false,
      single: "disabled",
      consume: false,
      crossfade: 0,
      elapsed: 0,
      duration: 12,
      current: { position: 0, id: 1 },
      items: [
        {
          id: 1,
          position: 0,
          path: "/music/A/01.flac",
          duration: 12,
          tags: { Title: ["Fallback title"], Artist: ["Fallback artist"] },
          owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
        }
      ]
    },
    0,
    0
  );
  expect(player.currentFile).toBe("/music/A/01.flac");

  const albumTree: ViewTree = {
    id: "A",
    location: { kind: "dir", path: "/music/A" },
    tags: { album: "A" },
    objects: {},
    images: {},
    nodes: {
      track: [
        {
          location: {
            kind: "file",
            path: "/music/A/01.flac",
            byte_size: 1,
            mtime: 1
          },
          tags: {
            title: "Real title",
            artist: "Real artist",
            lyrics: "hello lyrics"
          },
          objects: { info: { duration_formatted: "1:23" } }
        }
      ]
    }
  };

  await view.handleMessage({
    type: "VIEW",
    view: "queue",
    targets: [{ media: "album", id: "A" }],
    trees: { album: { A: albumTree } }
  });

  const { body } = render(TrackPanel);

  expect(body).toContain("Real title");
  expect(body).toContain("hello lyrics");
});
