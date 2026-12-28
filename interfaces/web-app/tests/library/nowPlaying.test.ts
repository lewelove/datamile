import { describe, expect, test } from "bun:test";
import { PLACEHOLDER, displayedItem, queueTrack } from "../../src/library/nowPlaying.ts";
import type { PlayerSnapshot } from "../../src/library/nowPlaying.ts";
import type { MpdSessionItem, ViewTree } from "../../src/types.ts";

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
    hasSessionFrame: true,
    currentOwners: [{ media: "album", id: "album-b", steps: ["nodes", "track", 4] }],
    currentFile: "second.flac",
    current: { position: 1, id: 1 },
    duration: 61,
    queue: [firstTrack, secondTrack],
    ...overrides
  };
}

function treeOf(media: string, id: string): ViewTree | null {
  if (media !== "album") {
    return null;
  }
  if (id === "album-b") {
    return {
      nodes: {
        track: [
          { tags: { title: "T1", artist: "A1" } },
          { tags: { title: "T2", artist: "A2" } },
          { tags: { title: "T3", artist: "A3" } },
          { tags: { title: "Second Entity", artist: "Artist Entity" } }
        ]
      }
    };
  }
  if (id === "album-a") {
    return {
      nodes: {
        track: [
          {
            tags: { title: "Tree title", artist: "Tree artist" },
            info: {
              tracknumber: 3,
              discnumber: 2,
              duration_formatted: "2:00",
              duration_milliseconds: 120000
            }
          }
        ]
      }
    };
  }
  return null;
}

const untaggedTrackTree: ViewTree = {
  nodes: {
    track: [{ tags: {} }, { tags: {} }, { tags: {} }, { tags: {} }]
  }
};

describe("displayedItem", () => {
  // The current item comes from the session's current pointer and item list.
  test("a playing player shows the current item", () => {
    expect(displayedItem(player(), treeOf)).toEqual({
      id: 1,
      mediaId: "album-b",
      nodeIndex: 3,
      file: "second.flac",
      title: "Second Entity",
      artist: "Artist Entity",
      durationSeconds: 61
    });
  });

  // A paused player keeps the current item.
  test("a paused player keeps the current item", () => {
    expect(displayedItem(player({ state: "paused" }), treeOf)?.file).toBe("second.flac");
  });

  // Before a session frame, the current item maps to nothing. A missing guard
  // would show a track from stale player fields.
  test("a player without a session frame shows nothing", () => {
    expect(displayedItem(player({ hasSessionFrame: false }), treeOf)).toBeNull();
  });

  // A player with no current item shows no displayed item.
  test("a player without a current item shows nothing", () => {
    expect(
      displayedItem(player({ state: "stopped", currentFile: null, current: null }), treeOf)
    ).toBeNull();
    expect(displayedItem(player({ currentFile: null }), treeOf)).toBeNull();
  });

  // A current item without an album owner keeps its row and uses placeholders
  // for its display fields.
  test("an unregistered current item uses placeholders", () => {
    expect(
      displayedItem(
        player({
          currentOwners: [],
          currentFile: "unknown.flac",
          current: { position: 0, id: 9 },
          duration: 61.5
        }),
        treeOf
      )
    ).toEqual({
      id: 9,
      mediaId: null,
      nodeIndex: null,
      file: "unknown.flac",
      title: PLACEHOLDER,
      artist: PLACEHOLDER,
      durationSeconds: 61.5
    });
  });

  // An owned current item with no matching tree keeps empty title and artist
  // fields and its session duration. A placeholder fallback would mark the
  // owned item as unowned.
  test("an owned current item without a tree keeps empty fields", () => {
    expect(displayedItem(player(), () => null)).toEqual({
      id: 1,
      mediaId: "album-b",
      nodeIndex: 3,
      file: "second.flac",
      title: "",
      artist: "",
      durationSeconds: 61
    });
  });

  // An owned current item whose tree track has no title or artist tags keeps
  // empty fields. A placeholder fallback would mark the owned item as unowned.
  test("an owned current item with missing tags keeps empty fields", () => {
    const item = displayedItem(player(), () => untaggedTrackTree);
    expect(item?.title).toBe("");
    expect(item?.artist).toBe("");
  });

  // An item owned only by another media type is still owned. It keeps empty
  // Entity fields instead of a placeholder.
  test("a current item owned by another media type keeps empty fields", () => {
    const item = displayedItem(
      player({ currentOwners: [{ media: "book", id: "book-a", steps: [] }] }),
      () => null
    );
    expect(item?.title).toBe("");
    expect(item?.artist).toBe("");
  });
});

describe("queueTrack", () => {
  // A tree joined by the owner pair supplies the Entity display fields.
  test("joins a queue item to its album tree", () => {
    const row = queueTrack(firstTrack, 0, treeOf);
    expect(row.title).toBe("Tree title");
    expect(row.artist).toBe("Tree artist");
    expect(row.trackNo).toBe("3");
    expect(row.discNo).toBe(2);
    expect(row.duration).toBe("2:00");
    expect(row.durationMs).toBe(120000);
    expect(row.albumId).toBe("album-a");
    expect(row.isActive).toBe(true);
  });

  // An owned queue item with no matching tree keeps empty display fields and
  // its session duration. A placeholder fallback would mark the owned item as
  // unowned.
  test("keeps empty fields and session duration without a tree", () => {
    const row = queueTrack(secondTrack, null, () => null);
    expect(row.title).toBe("");
    expect(row.artist).toBe("");
    expect(row.trackNo).toBe("");
    expect(row.duration).toBe("1:02");
    expect(row.durationMs).toBe(62000);
    expect(row.albumId).toBe("album-b");
    expect(row.isActive).toBe(false);
  });

  // An owned queue item whose tree track has no tags keeps empty display
  // fields and its session duration. A placeholder fallback would mark the
  // owned item as unowned.
  test("keeps empty fields for missing tree tags", () => {
    const row = queueTrack(secondTrack, null, () => untaggedTrackTree);
    expect(row.title).toBe("");
    expect(row.artist).toBe("");
    expect(row.trackNo).toBe("");
    expect(row.duration).toBe("1:02");
  });

  // An item with an empty owners list shows placeholders in its Entity fields
  // and keeps the session duration. A missing placeholder branch would make an
  // unowned row look empty.
  test("uses placeholders for an item with empty owners", () => {
    const row = queueTrack({ ...secondTrack, owners: [] }, null, () => null);
    expect(row.title).toBe(PLACEHOLDER);
    expect(row.artist).toBe(PLACEHOLDER);
    expect(row.trackNo).toBe(PLACEHOLDER);
    expect(row.duration).toBe("1:02");
    expect(row.durationMs).toBe(62000);
  });

  // A queue item owned only by another media type keeps empty Entity fields
  // instead of a placeholder. A check for the album owner instead of the owner
  // list would mark it as unowned.
  test("an item owned by another media type keeps empty fields", () => {
    const row = queueTrack(
      { ...secondTrack, owners: [{ media: "book", id: "book-a", steps: [] }] },
      null,
      () => null
    );
    expect(row.title).toBe("");
    expect(row.artist).toBe("");
    expect(row.trackNo).toBe("");
  });

  // Track and disc numbers come from track info, including digit strings.
  test("reads track and disc numbers from info", () => {
    const trackTree: ViewTree = {
      nodes: {
        track: [
          {
            tags: { title: "Info track", artist: "Info artist" },
            info: {
              tracknumber: "7",
              discnumber: "2",
              duration_formatted: "3:00",
              duration_milliseconds: "180000"
            }
          }
        ]
      }
    };
    const row = queueTrack(firstTrack, null, () => trackTree);
    expect(row.title).toBe("Info track");
    expect(row.artist).toBe("Info artist");
    expect(row.trackNo).toBe("7");
    expect(row.discNo).toBe(2);
    expect(row.duration).toBe("3:00");
    expect(row.durationMs).toBe(180000);
  });
});
