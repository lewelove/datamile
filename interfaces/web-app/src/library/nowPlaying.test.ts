import { describe, expect, test } from "bun:test";
import { displayedItem, queueTrack } from "./nowPlaying.ts";
import type { PlayerSnapshot } from "./nowPlaying.ts";
import type { MpdSessionItem, ViewTree } from "../types.ts";

const firstTrack: MpdSessionItem = {
  id: 0,
  position: 0,
  path: "first.flac",
  duration: 61,
  tags: { Title: ["First"], Artist: ["Artist A"] },
  owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
};

const secondTrack: MpdSessionItem = {
  id: 1,
  position: 1,
  path: "second.flac",
  duration: 62,
  tags: { Title: ["Second"], Artist: ["Artist B"] },
  owners: [{ media: "album", id: "album-b", steps: ["nodes", "track", 4] }]
};

function player(overrides: Partial<PlayerSnapshot> = {}): PlayerSnapshot {
  return {
    state: "playing",
    currentOwners: [{ media: "album", id: "album-b", steps: ["nodes", "track", 4] }],
    currentFile: "second.flac",
    title: "Second",
    artist: "Artist B",
    duration: 61,
    queue: [firstTrack, secondTrack],
    ...overrides
  };
}

describe("displayedItem", () => {
  // The current item comes from the session's current pointer and item list.
  test("a playing player shows the current item", () => {
    expect(displayedItem(player())).toEqual({
      id: null,
      mediaId: "album-b",
      nodeIndex: 3,
      file: "second.flac",
      title: "Second",
      artist: "Artist B",
      durationSeconds: 61
    });
  });

  // A paused player keeps the current item.
  test("a paused player keeps the current item", () => {
    expect(displayedItem(player({ state: "paused" }))?.file).toBe("second.flac");
  });

  // A player with no current item shows no displayed item.
  test("a player without a current item shows nothing", () => {
    expect(
      displayedItem(player({ state: "stopped", currentFile: null, title: "", artist: "" }))
    ).toBeNull();
    expect(displayedItem(player({ currentFile: null }))).toBeNull();
  });

  // A current item without an album owner keeps its tags and duration.
  test("an unregistered current item keeps its session fields", () => {
    expect(
      displayedItem(
        player({
          currentOwners: [],
          currentFile: "unknown.flac",
          title: "Unknown",
          artist: "",
          duration: 61.5
        })
      )
    ).toEqual({
      id: null,
      mediaId: null,
      nodeIndex: null,
      file: "unknown.flac",
      title: "Unknown",
      artist: "",
      durationSeconds: 61.5
    });
  });
});

describe("queueTrack", () => {
  function treeOf(media: string, id: string): ViewTree | null {
    if (media !== "album" || id !== "album-a") {
      return null;
    }
    return {
      nodes: {
        track: [
          {
            tags: { title: "Tree title", artist: "Tree artist", tracknumber: 3, discnumber: 2 },
            objects: { info: { duration_formatted: "2:00", duration_milliseconds: 120000 } }
          }
        ]
      }
    };
  }

  // A tree joined by the owner pair supplies tags and duration.
  test("joins a queue item to its album tree", () => {
    const row = queueTrack(firstTrack, 0, treeOf);
    expect(row.title).toBe("Tree title");
    expect(row.artist).toBe("Tree artist");
    expect(row.trackNo).toBe(3);
    expect(row.discNo).toBe(2);
    expect(row.duration).toBe("2:00");
    expect(row.durationMs).toBe(120000);
    expect(row.albumId).toBe("album-a");
    expect(row.isActive).toBe(true);
  });

  // An item with no matching tree falls back to its session tags and duration.
  test("falls back to session tags and duration", () => {
    const row = queueTrack(secondTrack, null, treeOf);
    expect(row.title).toBe("Second");
    expect(row.artist).toBe("Artist B");
    expect(row.duration).toBe("1:02");
    expect(row.durationMs).toBe(62000);
    expect(row.albumId).toBe("album-b");
    expect(row.isActive).toBe(false);
  });
});
