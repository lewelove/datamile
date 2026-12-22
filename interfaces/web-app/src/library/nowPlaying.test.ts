import { describe, expect, test } from "bun:test";
import { displayedItem } from "./nowPlaying.ts";
import type { PlayerSnapshot } from "./nowPlaying.ts";
import type { QueueItem } from "../types.ts";

const firstTrack: QueueItem = {
  id: 0,
  file: "first.flac",
  title: "First",
  artist: "Artist A",
  owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
};

const secondTrack: QueueItem = {
  id: 1,
  file: "second.flac",
  title: "Second",
  artist: "Artist B",
  owners: [{ media: "album", id: "album-b", steps: ["nodes", "track", 4] }]
};

function player(overrides: Partial<PlayerSnapshot> = {}): PlayerSnapshot {
  return {
    state: "play",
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
  test("a playing player shows the current track", () => {
    expect(displayedItem(player())).toEqual({
      mediaId: "album-b",
      nodeIndex: 3,
      file: "second.flac",
      title: "Second",
      artist: "Artist B",
      durationSeconds: 61
    });
  });

  test("a paused player keeps the current track", () => {
    expect(displayedItem(player({ state: "pause" }))?.file).toBe("second.flac");
  });

  test("a stopped player shows the first queue entry", () => {
    expect(
      displayedItem(
        player({
          state: "stop",
          currentOwners: [],
          currentFile: "",
          title: "",
          artist: "",
          duration: 0
        })
      )
    ).toEqual({
      mediaId: "album-a",
      nodeIndex: 0,
      file: "first.flac",
      title: "First",
      artist: "Artist A",
      durationSeconds: 0
    });
  });

  test("a stopped player with an empty queue shows nothing", () => {
    expect(
      displayedItem(
        player({
          state: "stop",
          currentOwners: [],
          currentFile: "",
          queue: []
        })
      )
    ).toBeNull();
  });

  test("an unregistered playing track does not borrow a queue album", () => {
    expect(
      displayedItem(
        player({
          currentOwners: [],
          currentFile: "unknown.flac",
          title: "Unknown",
          artist: ""
        })
      )
    ).toEqual({
      mediaId: null,
      nodeIndex: null,
      file: "unknown.flac",
      title: "Unknown",
      artist: "",
      durationSeconds: 61
    });
  });

  test("an unregistered first queue entry stays unregistered", () => {
    const unregistered: QueueItem = {
      id: 0,
      file: "unknown.flac",
      owners: []
    };

    expect(
      displayedItem(player({ state: "stop", currentFile: "", queue: [unregistered] }))
    ).toEqual({
      mediaId: null,
      nodeIndex: null,
      file: "unknown.flac",
      title: "",
      artist: "",
      durationSeconds: 0
    });
  });
});
