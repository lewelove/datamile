import type { MpdPlayerSession } from "../../src/types.ts";
import { UI_STATE_KEY, type UiStorage } from "../../src/library/persistence.svelte.ts";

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

/** One active MPD player session with an empty queue, for component tests. */
export function emptyMpdSession(): MpdPlayerSession {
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
