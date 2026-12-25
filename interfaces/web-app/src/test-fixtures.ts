import type { MpdSession } from "./types.ts";
import { UI_STATE_KEY, type UiStorage } from "./library/persistence.svelte.ts";

export function fakeStorage(initial: string | null = null): UiStorage & { value: string | null } {
  return {
    value: initial,
    getItem(key: string) {
      return key === UI_STATE_KEY ? this.value : null;
    },
    setItem(key: string, value: string) {
      if (key === UI_STATE_KEY) {
        this.value = value;
      }
    }
  };
}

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
