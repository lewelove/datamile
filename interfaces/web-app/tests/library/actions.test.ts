import { describe, expect, test } from "bun:test";
import {
  PLAYBACK_ACTIONS,
  SHORTCUT_ACTIONS,
  actionShortcut,
  albumTargets,
  entityTargets,
  playbackControlsAvailable,
  runAlbumPlaybackAction,
  runDiscPlaybackAction,
  runPlaybackShortcut,
  runQueueRowJump,
  runTrackPlaybackAction,
  runTransportAction
} from "../../src/library/actions.ts";
import type { AlbumLock } from "../../src/types.ts";

function track(title: string) {
  return {
    tags: { title },
    location: {
      kind: "file" as const,
      path: `/music/A/${title}.flac`,
      byte_size: 1,
      mtime: 1
    }
  };
}

function album(): AlbumLock {
  return {
    id: "A",
    location: { kind: "dir", path: "/music/A" },
    tags: { album: "A" },
    nodes: {
      track: [track("One"), track("Two"), track("Three"), track("Four")]
    }
  };
}

/** One captured `POST /api/x` body. */
async function captureAction(run: () => Promise<unknown>): Promise<unknown[]> {
  const posted: unknown[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (url: string | URL | Request, init?: RequestInit) => {
    if (String(url) !== "/api/x") {
      throw new Error(`playback calls must use /api/x, got ${String(url)}`);
    }
    posted.push(JSON.parse(String(init?.body)));
    return new Response(JSON.stringify({ status: "ok" }), { status: 200 });
  }) as typeof fetch;

  try {
    await run();
  } finally {
    globalThis.fetch = original;
  }
  return posted;
}

describe("action targets", () => {
  // One entity target defaults to the whole Entity; the menu target still
  // works for non-playback open actions.
  test("builds one target object with the requested steps", () => {
    expect(entityTargets("album", "A")).toEqual([{ media: "album", id: "A", steps: [] }]);
    expect(entityTargets("album", "A", ["tags", "album"])).toEqual([
      { media: "album", id: "A", steps: ["tags", "album"] }
    ]);
  });

  // A missing id sends no target at all.
  test("builds no target without an id", () => {
    expect(entityTargets("album", null)).toEqual([]);
    expect(albumTargets("A")).toEqual([{ media: "album", id: "A", steps: [] }]);
  });

  // Play and queue album send one whole album target each. The config Action
  // expands its track paths.
  test("posts album actions with a whole album target", async () => {
    const posted = await captureAction(async () => {
      await runAlbumPlaybackAction(PLAYBACK_ACTIONS.playAlbum, "A");
      await runAlbumPlaybackAction(PLAYBACK_ACTIONS.queueAlbum, "A");
    });

    expect(posted).toEqual([
      {
        name: "play_album",
        targets: [{ media: "album", id: "A", steps: [] }],
        options: null,
        execute: true
      },
      {
        name: "queue_album",
        targets: [{ media: "album", id: "A", steps: [] }],
        options: null,
        execute: true
      }
    ]);
  });

  // Disc actions send the whole album target and the discnumber in options[0].
  test("posts disc actions with the disc option", async () => {
    const posted = await captureAction(async () => {
      await runDiscPlaybackAction(PLAYBACK_ACTIONS.playDisc, "A", 2);
      await runDiscPlaybackAction(PLAYBACK_ACTIONS.queueDisc, "A", 1);
    });

    expect(posted).toEqual([
      {
        name: "play_disc",
        targets: [{ media: "album", id: "A", steps: [] }],
        options: ["2"],
        execute: true
      },
      {
        name: "queue_disc",
        targets: [{ media: "album", id: "A", steps: [] }],
        options: ["1"],
        execute: true
      }
    ]);
  });

  // Track actions send one clicked track target with a 1-based index and no
  // options. A wrong index makes the config Action read the wrong track.
  test("posts track action with the clicked track target", async () => {
    const posted = await captureAction(async () => {
      await runTrackPlaybackAction(PLAYBACK_ACTIONS.playTrack, "A", album(), 3);
    });

    expect(posted).toEqual([
      {
        name: "play_track",
        targets: [{ media: "album", id: "A", steps: ["nodes", "track", 4] }],
        options: null,
        execute: true
      }
    ]);
  });

  // The alternate `nodes.tracks` list name stays addressable by its key.
  test("uses the declared track list key", async () => {
    const lock: AlbumLock = {
      id: "B",
      location: { kind: "dir", path: "/music/B" },
      nodes: { tracks: [track("Only")] }
    };

    const posted = await captureAction(async () => {
      await runTrackPlaybackAction(PLAYBACK_ACTIONS.playTrack, "B", lock, 0);
    });

    expect(posted).toEqual([
      {
        name: "play_track",
        targets: [{ media: "album", id: "B", steps: ["nodes", "tracks", 1] }],
        options: null,
        execute: true
      }
    ]);
  });

  // Each control is available only when its own Action is declared and MPD is
  // present. This catches one declaration turning on every control.
  test("reports each declared playback control only with MPD", () => {
    expect(playbackControlsAvailable([PLAYBACK_ACTIONS.playAlbum], true)).toEqual({
      playAlbum: true,
      playDisc: false,
      playTrack: false,
      queueAlbum: false,
      queueDisc: false,
      togglePause: false,
      next: false,
      previous: false,
      jump: false
    });
    expect(playbackControlsAvailable(Object.values(PLAYBACK_ACTIONS), true)).toEqual({
      playAlbum: true,
      playDisc: true,
      playTrack: true,
      queueAlbum: true,
      queueDisc: true,
      togglePause: true,
      next: true,
      previous: true,
      jump: true
    });
    expect(playbackControlsAvailable(Object.values(PLAYBACK_ACTIONS), false)).toEqual({
      playAlbum: false,
      playDisc: false,
      playTrack: false,
      queueAlbum: false,
      queueDisc: false,
      togglePause: false,
      next: false,
      previous: false,
      jump: false
    });
    expect(playbackControlsAvailable([], true)).toEqual({
      playAlbum: false,
      playDisc: false,
      playTrack: false,
      queueAlbum: false,
      queueDisc: false,
      togglePause: false,
      next: false,
      previous: false,
      jump: false
    });
  });

  // Pause, next, and previous post their Action names with an empty target
  // list. A queue row posts jump with the item id in options[0].
  test("posts transport actions and the queue item jump option", async () => {
    const posted = await captureAction(async () => {
      await runTransportAction(PLAYBACK_ACTIONS.togglePause);
      await runTransportAction(PLAYBACK_ACTIONS.next);
      await runTransportAction(PLAYBACK_ACTIONS.previous);
      expect(await runQueueRowJump(42, [PLAYBACK_ACTIONS.jump], true)).toBe(true);
    });

    expect(posted).toEqual([
      { name: "toggle_pause", targets: [], options: null, execute: true },
      { name: "next", targets: [], options: null, execute: true },
      { name: "previous", targets: [], options: null, execute: true },
      { name: "jump", targets: [], options: ["42"], execute: true }
    ]);
  });

  // A queue row posts no jump while the Action is undeclared or MPD is off,
  // so a click on a disabled row cannot restart the current item.
  test("skips the queue row jump while jump is unavailable", async () => {
    const posted = await captureAction(async () => {
      expect(await runQueueRowJump(42, [], true)).toBe(false);
      expect(await runQueueRowJump(42, [PLAYBACK_ACTIONS.jump], false)).toBe(false);
    });
    expect(posted).toEqual([]);
  });

  // Space calls toggle_pause only when the Action is declared and MPD is
  // present; other keys stay unhandled. A regression that consumes another
  // key breaks browser behavior for that key.
  test("routes Space to toggle_pause and leaves other keys alone", async () => {
    const unhandled = await captureAction(async () => {
      expect(runPlaybackShortcut("Enter", [PLAYBACK_ACTIONS.togglePause], true)).toBe(false);
      expect(runPlaybackShortcut("Space", [], true)).toBe(false);
      expect(runPlaybackShortcut("Space", [PLAYBACK_ACTIONS.togglePause], false)).toBe(false);
    });
    expect(unhandled).toEqual([]);

    const posted = await captureAction(async () => {
      expect(runPlaybackShortcut("Space", [PLAYBACK_ACTIONS.togglePause], true)).toBe(true);
    });
    expect(posted).toEqual([{ name: "toggle_pause", targets: [], options: null, execute: true }]);
  });

  // Each ctrl or cmd key maps to its configured Action only when that Action
  // is declared. A missing map entry or undeclared Action runs nothing.
  test("maps ctrl and cmd shortcuts to declared Actions", () => {
    const events = [
      { ctrlKey: true, metaKey: false, key: ",", code: "Comma" },
      { ctrlKey: false, metaKey: true, key: "T", code: "KeyT" },
      { ctrlKey: true, metaKey: false, key: "l", code: "KeyL" },
      { ctrlKey: true, metaKey: false, key: "d", code: "KeyD" }
    ];
    const actions = [
      SHORTCUT_ACTIONS.config,
      SHORTCUT_ACTIONS.terminal,
      SHORTCUT_ACTIONS.lock,
      SHORTCUT_ACTIONS.folder
    ];

    expect(events.map((event) => actionShortcut(event, actions))).toEqual([
      { name: SHORTCUT_ACTIONS.config, albumTargeted: false },
      { name: SHORTCUT_ACTIONS.terminal, albumTargeted: true },
      { name: SHORTCUT_ACTIONS.lock, albumTargeted: true },
      { name: SHORTCUT_ACTIONS.folder, albumTargeted: true }
    ]);
    expect(
      actionShortcut({ ctrlKey: true, metaKey: false, key: "t", code: "KeyT" }, [])
    ).toBeNull();
    expect(
      actionShortcut({ ctrlKey: false, metaKey: false, key: "t", code: "KeyT" }, actions)
    ).toBeNull();
    expect(
      actionShortcut({ ctrlKey: true, metaKey: false, key: "x", code: "KeyX" }, actions)
    ).toBeNull();
  });
});
