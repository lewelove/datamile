import { beforeEach, expect, test } from "bun:test";
import { render } from "svelte/server";
import QueuePanel from "../../../src/modules/QueueView/QueuePanel.svelte";
import { view } from "../../../src/library/view.svelte.ts";
import { applySession } from "../../../src/modules/player.svelte.ts";
import type { MpdPlayerSession, MpdSessionItem, ViewTree } from "../../../src/types.ts";

function queueSession(item: MpdSessionItem): MpdPlayerSession {
  return {
    state: "playing",
    volume: 80,
    repeat: false,
    random: false,
    single: "disabled",
    consume: false,
    crossfade: 0,
    elapsed: 0,
    duration: item.duration ?? 60,
    current: { position: item.position, id: item.id },
    items: [item]
  };
}

function albumTree(): ViewTree {
  return {
    id: "A",
    location: { kind: "dir", path: "/music/A" },
    tags: { album: "Album A", albumartist: "Artist", date: "2001" },
    info: { total_discs: 2, duration_formatted: "12:34" },
    nodes: {
      track: [
        {
          tags: { title: "Track One", artist: "Artist" },
          info: {
            tracknumber: 1,
            discnumber: 1,
            duration_formatted: "1:00",
            duration_milliseconds: 60000
          }
        }
      ]
    }
  };
}

beforeEach(() => {
  applySession({ state: "disabled" }, 0, 0);
});

// Queue headers read tags for text and info for album duration. The row keeps
// its track info values from the joined album tree.
// This catches a header or row that reads the wrong field owner or mixed tags.
test("renders album header and track fields from tags and info", async () => {
  applySession(
    queueSession({
      id: 1,
      position: 0,
      path: "/music/A/01.flac",
      duration: 60,
      tags: { Title: ["Session title"] },
      owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
    }),
    1,
    0
  );
  await view.handleMessage({
    type: "VIEW",
    view: "queue",
    targets: [{ media: "album", id: "A" }],
    trees: { album: { A: albumTree() } }
  });

  const { body } = render(QueuePanel);
  expect(body).toContain("Album A");
  expect(body).toContain("Artist");
  expect(body).toContain("2001");
  expect(body).toContain("12:34");
  expect(body).toContain("Disc 1");
  expect(body).toContain("Track One");
  expect(body).toContain("1:00");
  expect(body).not.toContain("Session title");
});

// A null album tree field reads as empty. The queue header still renders the
// other owner fields from the same tree.
// This catches a renderer that prints null text or drops the whole tree.
test("renders null queue header fields as empty", async () => {
  applySession(
    queueSession({
      id: 2,
      position: 0,
      path: "/music/A/01.flac",
      duration: 60,
      tags: {},
      owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
    }),
    2,
    0
  );
  await view.handleMessage({
    type: "VIEW",
    view: "queue",
    targets: [{ media: "album", id: "A" }],
    trees: {
      album: {
        A: {
          id: "A",
          location: { kind: "dir", path: "/music/A" },
          tags: null,
          info: null,
          nodes: {
            track: [
              {
                tags: { title: "Track One" }
              }
            ]
          }
        }
      }
    }
  });

  const { body } = render(QueuePanel);
  expect(body).toContain("Track One");
  expect(body).not.toContain("null");
});
