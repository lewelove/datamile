import { beforeEach, describe, expect, test } from "bun:test";
import {
  applySession,
  applySessionDelta,
  elapsedAt,
  player
} from "../../src/modules/player.svelte.ts";
import { resetPlayer } from "../support/app-state.ts";
import type { MpdPlayerSession, MpdSessionItem } from "../../src/types.ts";

const item: MpdSessionItem = {
  id: 7,
  position: 0,
  path: "/music/A/01.flac",
  duration: 100,
  tags: { Title: ["Title"], Artist: ["Artist"] },
  owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
};

function session(overrides: Partial<MpdPlayerSession> = {}): MpdPlayerSession {
  return {
    state: "playing",
    volume: 80,
    repeat: false,
    random: false,
    single: "disabled",
    consume: false,
    crossfade: 0,
    elapsed: 10,
    duration: 100,
    current: { position: 0, id: 7 },
    items: [item],
    ...overrides
  };
}

beforeEach(() => {
  resetPlayer();
});

describe("SESSIONS apply", () => {
  // One full frame sets the session frame flag, player, current item, queue,
  // owners, and revision. A missing flag update would hide all current item
  // fields after a reload.
  test("applies the session object and current item", () => {
    player.hasSessionFrame = false;
    applySession(session(), 1, 1000);
    expect(player.hasSessionFrame).toBe(true);
    expect(player.hasMpd).toBe(true);
    expect(player.state).toBe("playing");
    expect(player.revision).toBe(1);
    expect(elapsedAt(1000)).toBe(10);
    expect(player.duration).toBe(100);
    expect(player.currentFile).toBe("/music/A/01.flac");
    expect(player.currentOwners[0].id).toBe("album-a");
    expect(player.queue).toHaveLength(1);
    expect(player.lastUpdated).toBe(1000);
  });

  // Lifecycle states clear the player and queue, hide MPD controls, and keep
  // the session frame flag. A flag reset would make a delivered lifecycle
  // session look like a page with no session yet.
  test("disabled and unavailable clear the player state", () => {
    for (const state of ["disabled", "unavailable"] as const) {
      applySession(session(), 1, 1000);
      applySession({ state }, 2, 2000);
      expect(player.hasSessionFrame).toBe(true);
      expect(player.hasMpd).toBe(false);
      expect(player.state).toBe("stopped");
      expect(player.currentFile).toBeNull();
      expect(player.queue).toEqual([]);
      expect(player.elapsed).toBe(0);
      expect(player.revision).toBe(2);
    }
  });

  // The current pointer selects the item at its position and id.
  test("resolves current from the item list", () => {
    const other: MpdSessionItem = {
      ...item,
      id: 8,
      position: 1,
      path: "/music/A/02.flac",
      tags: { Title: ["Other"] }
    };
    applySession(session({ items: [item, other], current: { position: 1, id: 8 } }), 1, 0);
    expect(player.currentFile).toBe("/music/A/02.flac");
    expect(player.currentOwners[0].id).toBe("album-a");
  });
});

describe("SESSIONS_DELTA apply", () => {
  // A delta with the matching base replaces present fields and keeps absent
  // fields and items. A bad base leaves the player unchanged.
  test("merges a delta only when the base matches", () => {
    applySession(session({ elapsed: 10, volume: 80 }), 5, 1000);
    expect(applySessionDelta(5, 6, { state: "paused", volume: 55, elapsed: 12 }, 2000)).toBe(true);
    expect(player.state).toBe("paused");
    expect(player.volume).toBe(55);
    expect(player.sampledElapsed).toBe(12);
    expect(player.revision).toBe(6);
    expect(player.currentFile).toBe("/music/A/01.flac");
    expect(player.queue).toEqual([item]);

    expect(applySessionDelta(5, 7, { state: "playing" }, 3000)).toBe(false);
    expect(player.state).toBe("paused");
    expect(player.revision).toBe(6);
  });

  // Explicit null duration and current in a delta clear those values.
  test("applies explicit null fields", () => {
    applySession(session({ duration: 100, current: { position: 0, id: 7 } }), 1, 1000);
    expect(applySessionDelta(1, 2, { duration: null, current: null }, 2000)).toBe(true);
    expect(player.duration).toBeNull();
    expect(player.current).toBeNull();
    expect(player.currentFile).toBeNull();
    expect(player.queue).toEqual([item]);
  });

  // Present items replace the whole queue array.
  test("replaces the whole item array", () => {
    applySession(session(), 1, 1000);
    const other: MpdSessionItem = {
      ...item,
      id: 8,
      position: 0,
      path: "/music/A/02.flac",
      tags: { Title: ["Other"] }
    };
    expect(applySessionDelta(1, 2, { items: [other] }, 2000)).toBe(true);
    expect(player.queue).toEqual([other]);
    expect(player.volume).toBe(80);
  });

  // A successful delta keeps the session frame flag true. A missing flag update
  // would hide current item fields after the next delta.
  test("keeps the session frame flag after a delta", () => {
    applySession(session({ elapsed: 10, volume: 80 }), 5, 1000);
    player.hasSessionFrame = false;
    expect(applySessionDelta(5, 6, { volume: 55 }, 2000)).toBe(true);
    expect(player.hasSessionFrame).toBe(true);
  });

  // Elapsed keeps its local base when a delta omits elapsed, and resets when
  // the delta carries elapsed.
  test("resets elapsed only when the delta carries it", () => {
    applySession(session({ elapsed: 10, duration: 100 }), 1, 1000);
    expect(elapsedAt(4000)).toBe(13);

    expect(applySessionDelta(1, 2, { volume: 50 }, 4000)).toBe(true);
    expect(player.volume).toBe(50);
    expect(elapsedAt(5000)).toBe(14);

    expect(applySessionDelta(2, 3, { elapsed: 20 }, 5000)).toBe(true);
    expect(elapsedAt(6000)).toBe(21);
  });
});

describe("local elapsed", () => {
  // Playing elapsed advances with wall time and caps at duration.
  test("ticks forward while playing and caps at duration", () => {
    applySession(session({ elapsed: 10, duration: 12 }), 1, 1000);
    expect(elapsedAt(2000)).toBe(11);
    expect(elapsedAt(10000)).toBe(12);
    expect(elapsedAt(3000)).toBe(12);
  });

  // A new full frame starts a fresh local elapsed base.
  test("resets on a new frame", () => {
    applySession(session({ elapsed: 10, duration: 100 }), 1, 1000);
    expect(elapsedAt(4000)).toBe(13);
    applySession(session({ elapsed: 20, duration: 100 }), 2, 5000);
    expect(player.elapsed).toBeGreaterThanOrEqual(20);
    expect(elapsedAt(6000)).toBe(21);
  });

  // Paused and stopped elapsed follow the frame value.
  test("paused and stopped follow the frame", () => {
    applySession(session({ state: "paused", elapsed: 30 }), 1, 1000);
    expect(elapsedAt(9000)).toBe(30);
    applySession(session({ state: "stopped", elapsed: 0 }), 2, 1000);
    expect(elapsedAt(9000)).toBe(0);
  });
});
