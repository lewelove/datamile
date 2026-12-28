import { expect, test } from "bun:test";
import { render } from "svelte/server";
import TrackPanel from "../../../src/modules/QueueView/TrackPanel.svelte";
import { view } from "../../../src/library/view.svelte.ts";
import { PLACEHOLDER } from "../../../src/library/nowPlaying.ts";
import { applySession, player } from "../../../src/modules/player.svelte.ts";
import { isMpdPlayerSession } from "../../../src/types.ts";
import type { MpdPlayerSession, MpdSessionItem, ViewTree } from "../../../src/types.ts";

function playingSession(item: MpdSessionItem): MpdPlayerSession {
  return {
    state: "playing",
    volume: 80,
    repeat: false,
    random: false,
    single: "disabled",
    consume: false,
    crossfade: 0,
    elapsed: 0,
    duration: item.duration ?? 12,
    current: { position: item.position, id: item.id },
    items: [item]
  };
}

function expectSessionTagsHidden(body: string) {
  expect(body).not.toContain("Session title");
  expect(body).not.toContain("Session artist");
}

// A session current item with an album tree shows the tree title and lyrics.
// A missing summary lookup would leave the header empty and hide the lyrics.
test("the queue track panel shows the full album track", async () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/A/01.flac",
      duration: 12,
      tags: { Title: ["Fallback title"], Artist: ["Fallback artist"] },
      owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
    }),
    0,
    0
  );
  expect(isMpdPlayerSession(player.session)).toBe(true);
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
          info: { duration_formatted: "1:23" }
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
  expect(body).toContain("1:23");
});

// Instrumental state comes from `info.instrumental` and text lyrics come from
// tags.
// This catches a display that reads a tag or omits the instrumental message.
test("the queue track panel reads instrumental from track info", async () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/A/01.flac",
      duration: 12,
      tags: {},
      owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
    }),
    0,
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
          tags: { album: "A" },
          nodes: {
            track: [
              {
                tags: { title: "Instrumental" },
                info: { instrumental: true, duration_formatted: "1:00" }
              }
            ]
          }
        }
      }
    }
  });

  const { body } = render(TrackPanel);
  expect(body).toContain("INSTRUMENTAL");
  expect(body).toContain("1:00");
});

// The track panel shows the encoding from `info.encoding` when the file path
// has no extension.
// This catches a panel that reads encoding from objects or ignores it.
test("the queue track panel reads encoding from track info", async () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/A/track",
      duration: 12,
      tags: {},
      owners: [{ media: "album", id: "A", steps: ["nodes", "track", 1] }]
    }),
    0,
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
          tags: { album: "A" },
          nodes: {
            track: [
              {
                location: { kind: "file", path: "/music/A/track", byte_size: 1, mtime: 1 },
                tags: { title: "Encoded" },
                info: { encoding: "mpeg", duration_formatted: "1:00" }
              }
            ]
          }
        }
      }
    }
  });

  const { body } = render(TrackPanel);
  expect(body).toContain("MP3");
  expect(body).toContain("Encoded");
});

// An unowned current item shows Entity field placeholders and the session
// duration. Raw session tags must stay hidden from Entity fields.
test("the queue track panel shows placeholders for an unowned current item", () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/unknown/01.flac",
      duration: 12,
      tags: { Title: ["Session title"], Artist: ["Session artist"] },
      owners: []
    }),
    0,
    0
  );

  const { body } = render(TrackPanel);

  expect(body).toContain(PLACEHOLDER);
  expect(body).toContain("0:12");
  expectSessionTagsHidden(body);
});

// Before any session frame arrives, the track panel header Entity fields stay
// empty. A placeholder fallback would label an unknown page as an unowned item.
test("the queue track panel keeps empty header fields before a session frame", () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/unknown/01.flac",
      duration: 12,
      tags: {},
      owners: []
    }),
    0,
    0
  );
  player.hasSessionFrame = false;

  const { body } = render(TrackPanel);

  expect(body).not.toContain(PLACEHOLDER);
});

// An owned current item with no matching tree shows empty Entity header
// fields and its session duration. A placeholder fallback would mark the owned
// item as unowned.
test("the queue track panel keeps empty fields for an owned item without a tree", () => {
  applySession(
    playingSession({
      id: 1,
      position: 0,
      path: "/music/no-tree/01.flac",
      duration: 12,
      tags: { Title: ["Session title"], Artist: ["Session artist"] },
      owners: [{ media: "album", id: "no-tree", steps: ["nodes", "track", 1] }]
    }),
    0,
    0
  );

  const { body } = render(TrackPanel);

  expect(body).not.toContain(PLACEHOLDER);
  expect(body).toContain("0:12");
  expectSessionTagsHidden(body);
});

// A lifecycle session with no current item renders empty header Entity
// fields. A placeholder fallback would mark an absent item as unowned.
test("the queue track panel keeps empty header fields for a lifecycle session", () => {
  applySession({ state: "disabled" }, 1, 0);

  const { body } = render(TrackPanel);

  expect(body).not.toContain(PLACEHOLDER);
});
