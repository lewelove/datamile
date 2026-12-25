import type { MpdPlayerSession, MpdSession, MpdSessionDelta, MpdSessionItem } from "../types.ts";
import { isMpdPlayerSession } from "../types.ts";

function currentItemOf(session: MpdPlayerSession): MpdSessionItem | null {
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
  session = $state.raw<MpdSession>({ state: "disabled" });
  hasSessionFrame = $state(false);
  sampledElapsed = $state(0);
  lastUpdated = $state(0);
  revision: number | null = null;

  private playerSession = $derived(isMpdPlayerSession(this.session) ? this.session : null);
  state = $derived(this.playerSession?.state ?? "stopped");
  volume = $derived(this.playerSession?.volume ?? 0);
  repeat = $derived(this.playerSession?.repeat ?? false);
  random = $derived(this.playerSession?.random ?? false);
  single = $derived(this.playerSession?.single ?? "disabled");
  consume = $derived(this.playerSession?.consume ?? false);
  crossfade = $derived(this.playerSession?.crossfade ?? 0);
  current = $derived(this.playerSession?.current ?? null);
  queue = $derived(this.playerSession?.items ?? []);
  currentItem = $derived(this.playerSession ? currentItemOf(this.playerSession) : null);
  currentOwners = $derived(this.currentItem?.owners ?? []);
  currentFile = $derived(this.currentItem?.path ?? null);
  duration = $derived(this.playerSession?.duration ?? null);

  get hasMpd(): boolean {
    return this.playerSession !== null;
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

  private resetElapsed(mpd: MpdPlayerSession, now: number) {
    this.sampledElapsed = mpd.elapsed;
    this.lastUpdated = now;
  }

  apply(mpd: MpdSession, revision: number, now: number) {
    this.hasSessionFrame = true;
    this.revision = revision;
    this.session = mpd;
    if (isMpdPlayerSession(mpd)) {
      this.resetElapsed(mpd, now);
      return;
    }
    this.sampledElapsed = 0;
    this.lastUpdated = 0;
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
    this.session = merged;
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
