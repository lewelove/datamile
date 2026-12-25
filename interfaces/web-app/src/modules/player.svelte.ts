import type {
  MpdPlayerSession,
  MpdPlayerState,
  MpdSession,
  MpdSessionDelta,
  MpdSessionItem,
  MpdSingleMode,
  OwnerTarget
} from "../types.ts";
import { isMpdPlayerSession } from "../types.ts";

function currentItem(session: MpdPlayerSession): MpdSessionItem | null {
  const pointer = session.current;
  if (!pointer) {
    return null;
  }
  return (
    session.items.find((item) => item.id === pointer.id && item.position === pointer.position) ??
    session.items.find((item) => item.id === pointer.id) ??
    null
  );
}

class PlayerStore {
  session = $state<MpdSession>({ state: "disabled" });
  hasSessionFrame = $state(false);
  state = $state<MpdPlayerState>("stopped");
  volume = $state(0);
  repeat = $state(false);
  random = $state(false);
  single = $state<MpdSingleMode>("disabled");
  consume = $state(false);
  crossfade = $state(0);
  current = $state<{ position: number; id: number } | null>(null);
  currentItem = $state<MpdSessionItem | null>(null);
  currentOwners = $state<OwnerTarget[]>([]);
  currentFile = $state<string | null>(null);
  duration = $state<number | null>(null);
  lastUpdated = $state(0);
  queue = $state<MpdSessionItem[]>([]);
  sampledElapsed = $state(0);
  revision: number | null = null;

  get hasMpd(): boolean {
    return isMpdPlayerSession(this.session);
  }

  get isPlaying(): boolean {
    return this.state === "playing";
  }

  get isStopped(): boolean {
    return this.state === "stopped";
  }

  get elapsed(): number {
    return elapsedAt(performance.now());
  }

  private clearPlayer(session: MpdSession, revision: number) {
    this.revision = revision;
    this.session = session;
    this.state = "stopped";
    this.volume = 0;
    this.repeat = false;
    this.random = false;
    this.single = "disabled";
    this.consume = false;
    this.crossfade = 0;
    this.current = null;
    this.currentItem = null;
    this.currentOwners = [];
    this.currentFile = null;
    this.sampledElapsed = 0;
    this.duration = null;
    this.lastUpdated = 0;
    this.queue = [];
  }

  private applyFields(mpd: MpdPlayerSession) {
    const current = currentItem(mpd);
    this.session = mpd;
    this.state = mpd.state;
    this.volume = mpd.volume;
    this.repeat = mpd.repeat;
    this.random = mpd.random;
    this.single = mpd.single;
    this.consume = mpd.consume;
    this.crossfade = mpd.crossfade;
    this.current = mpd.current;
    this.currentItem = current;
    this.currentOwners = current?.owners ?? [];
    this.currentFile = current?.path ?? null;
    this.duration = mpd.duration;
    this.queue = mpd.items;
  }

  private resetElapsed(mpd: MpdPlayerSession, now: number) {
    this.sampledElapsed = mpd.elapsed;
    this.lastUpdated = now;
  }

  apply(mpd: MpdSession, revision: number, now: number) {
    this.hasSessionFrame = true;
    if (!isMpdPlayerSession(mpd)) {
      this.clearPlayer(mpd, revision);
      return;
    }
    this.applyFields(mpd);
    this.resetElapsed(mpd, now);
    this.revision = revision;
  }

  applyDelta(base: number, revision: number, delta: MpdSessionDelta, now: number): boolean {
    if (!isMpdPlayerSession(this.session) || this.revision !== base) {
      return false;
    }
    const current = this.session;
    const merged: MpdPlayerSession = {
      state: delta.state ?? current.state,
      volume: delta.volume ?? current.volume,
      repeat: delta.repeat ?? current.repeat,
      random: delta.random ?? current.random,
      single: delta.single ?? current.single,
      consume: delta.consume ?? current.consume,
      crossfade: delta.crossfade ?? current.crossfade,
      elapsed: delta.elapsed ?? current.elapsed,
      duration: delta.duration === undefined ? current.duration : delta.duration,
      current: delta.current === undefined ? current.current : delta.current,
      items: delta.items ?? current.items
    };
    this.applyFields(merged);
    if (delta.elapsed !== undefined) {
      this.resetElapsed(merged, now);
    }
    this.hasSessionFrame = true;
    this.revision = revision;
    return true;
  }
}

export const player = new PlayerStore();

/** Applies one full `SESSIONS` frame and stores its revision as the base. */
export function applySession(mpd: MpdSession, revision: number, now = performance.now()) {
  player.apply(mpd, revision, now);
}

/** Applies one `SESSIONS_DELTA` frame when its base matches the player revision. */
export function applySessionDelta(
  base: number,
  revision: number,
  delta: MpdSessionDelta,
  now = performance.now()
): boolean {
  return player.applyDelta(base, revision, delta, now);
}

/** The local elapsed value at `now`, capped at a positive duration. */
export function elapsedAt(now = performance.now()): number {
  if (!player.hasMpd || !player.isPlaying) {
    return player.sampledElapsed;
  }
  let elapsed = player.sampledElapsed + Math.max(0, now - player.lastUpdated) / 1000;
  if (player.duration !== null && player.duration > 0) {
    elapsed = Math.min(elapsed, player.duration);
  }
  return elapsed;
}
