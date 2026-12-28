<script lang="ts">
import type { TrackNode } from "../../types.ts";
import { INFO_FIELDS, TAG_FIELDS, infoBoolean, tagText } from "../../library/fields.ts";

let {
  track = null,
  file = null
}: {
  track?: TrackNode | null;
  file?: string | null;
} = $props();

let scrollEl: HTMLDivElement | undefined = $state();

// LRC headers (`[ar:...]`, `[offset:...]`) carry no text; timestamps prefix each line.
const LRC_HEADER = /^\s*\[[a-z]+:[^\]]*\]\s*$/gim;
const LRC_TIMESTAMP = /^\s*(?:\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\])+/gm;

/** Synced `lyrics` wins over plain `unsynced_lyrics`, as in every other player. */
function rawLyrics(track: TrackNode): string {
  return tagText(track.tags, TAG_FIELDS.lyrics) || tagText(track.tags, TAG_FIELDS.unsyncedLyrics);
}

let isInstrumental = $derived(infoBoolean(track?.info, INFO_FIELDS.instrumental) === true);

let lyricsText = $derived.by(() => {
  if (!track || isInstrumental) {
    return "";
  }
  return rawLyrics(track).replace(LRC_HEADER, "").replace(LRC_TIMESTAMP, "").trim();
});

$effect(() => {
  void file;
  if (scrollEl) {
    scrollEl.scrollTop = 0;
  }
});
</script>

<div bind:this={scrollEl} class="lyrics-scroll">
  {#key file}
    {#if isInstrumental}
      <div class="instrumental-msg">INSTRUMENTAL</div>
    {:else if lyricsText}
      <div class="lyrics-content">
        {#each lyricsText.split(/\r?\n/) as line, i (i)}
          <p class="lyric-line">{line}</p>
        {/each}
      </div>
    {/if}
  {/key}
</div>

<style>
.lyrics-scroll {
  flex: 1;
  overflow-y: auto;
  width: 100%;
  min-height: 0;
  display: flex;
  flex-direction: column;
  scrollbar-width: none;
  mask-image: linear-gradient(
    to bottom,
    transparent 0,
    black 16px,
    black calc(100% - 16px),
    transparent 100%
  );
}

.lyrics-scroll::-webkit-scrollbar {
  width: 0;
}

.lyrics-content {
  font-family: var(--font-stack);
  font-size: 15px;
  line-height: 1.05;
  color: var(--text-main);
  text-align: center;
  padding: 16px 0;
  width: 100%;
}

.lyric-line {
  margin: 6px 14px;
  min-height: 0.3em;
  text-wrap: balance;
}

.instrumental-msg {
  margin: auto;
  font-family: var(--font-mono);
  font-size: 15px;
  line-height: 1.2;
  color: var(--text-main);
  text-align: center;
  display: flex;
  justify-content: center;
  align-items: center;
  height: 100%;
}
</style>
