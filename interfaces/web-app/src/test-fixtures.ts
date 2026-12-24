import type { MpdSession } from "./types.ts";

/** One MPD session with an empty queue, for component tests that need MPD on. */
export function emptyMpdSession(): MpdSession {
  return {
    state: "playing",
    volume: 80,
    repeat: false,
    random: false,
    single: "disabled",
    consume: false,
    crossfade: 0,
    elapsed: 0,
    duration: 120,
    current: null,
    items: []
  };
}
