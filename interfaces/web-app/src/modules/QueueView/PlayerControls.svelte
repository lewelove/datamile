<script lang="ts">
import { player } from "../player.svelte.ts";
import { nowPlaying } from "../../library/nowPlaying.svelte.ts";
import { collection } from "../../library/collection.svelte.ts";
import {
  PLAYBACK_ACTIONS,
  playbackControlsAvailable,
  runTransportAction,
  type TransportAction
} from "../../library/actions.ts";

let isPlaying = $derived(player.isPlaying);
let tickingElapsed = $state(0);
let duration = $derived(nowPlaying.item?.durationSeconds || player.duration || 0);
let progress = $derived(duration > 0 ? (tickingElapsed / duration) * 100 : 0);
let available = $derived(playbackControlsAvailable(collection.snapshot.actions, player.hasMpd));

function formatTime(totalSeconds: number) {
  const s = Math.floor(totalSeconds || 0);
  const m = Math.floor(s / 60);
  const rs = s % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${m}:${pad(rs)}`;
}

$effect(() => {
  tickingElapsed = player.elapsed || 0;
  if (!player.isPlaying) return;
  const interval = setInterval(() => {
    tickingElapsed = player.elapsed;
  }, 250);
  return () => clearInterval(interval);
});

async function runControl(name: TransportAction) {
  try {
    await runTransportAction(name);
  } catch (error) {
    console.error(error);
  }
}
</script>

{#if player.hasMpd}
  <footer class="player-controls">
    <div class="progress-container">
      <span class="time-display v-mono">{formatTime(tickingElapsed)}</span>
      <div class="progress-track">
        <div class="progress-fill" style:width="{progress}%"></div>
      </div>
      <span class="time-display v-mono">{formatTime(duration)}</span>
    </div>

    <div class="controls-container">
      {#if available.previous}
        <button
          type="button"
          class="v-btn-icon control-btn-lesser"
          onclick={() => void runControl(PLAYBACK_ACTIONS.previous)}
          title="Previous"
        >
          <span class="icon filled">skip_previous</span>
        </button>
      {/if}
      {#if available.togglePause}
        <button
          type="button"
          class="v-btn-icon control-btn"
          onclick={() => void runControl(PLAYBACK_ACTIONS.togglePause)}
          title="Toggle Play"
        >
          <span class="icon filled control">{isPlaying ? "pause" : "play_arrow"}</span>
        </button>
      {/if}
      {#if available.next}
        <button
          type="button"
          class="v-btn-icon control-btn-lesser"
          onclick={() => void runControl(PLAYBACK_ACTIONS.next)}
          title="Next"
        >
          <span class="icon filled">skip_next</span>
        </button>
      {/if}
    </div>
  </footer>
{/if}

<style>
.player-controls {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  padding-top: 16px;
  margin-top: 16px;
  gap: 16px;
}

.progress-container {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
}

.time-display {
  font-size: 12px;
  color: var(--text-subtle);
  user-select: none;
  width: 40px;
  text-align: center;
}

.progress-track {
  flex: 1;
  height: 4px;
  background-color: var(--border-muted);
  border-radius: 2px;
  position: relative;
  overflow: hidden;
}

.progress-fill {
  height: 100%;
  background-color: var(--text-muted);
  border-radius: 2px;
}

.controls-container {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
}

.control-btn {
  width: 36px;
  height: 36px;
  border-radius: 18px;
  font-size: 24px !important;
  flex-shrink: 0;
}

.control-btn-lesser {
  width: 32px;
  height: 32px;
  border-radius: 16px;
  flex-shrink: 0;
}
</style>
