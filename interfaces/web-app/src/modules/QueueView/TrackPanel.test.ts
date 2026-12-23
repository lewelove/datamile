import { expect, test } from "bun:test";
import { render } from "svelte/server";
import TrackPanel from "./TrackPanel.svelte";
import { view } from "../../library/view.svelte.ts";
import { player } from "../player.svelte.ts";
import type { ViewTree } from "../../types.ts";

test("the queue track panel shows the full album track", async () => {
  player.state = "play";
  player.currentFile = "/music/A/01.flac";
  player.currentOwners = [{ media: "album", id: "A", steps: ["nodes", "track", 1] }];
  player.title = "Fallback title";
  player.artist = "Fallback artist";
  player.duration = 12;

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
