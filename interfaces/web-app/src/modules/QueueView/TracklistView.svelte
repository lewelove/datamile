<script lang="ts">
import { collection } from "../../library/collection.svelte.ts";
import { player } from "../player.svelte.ts";
import { runQueueRowJump } from "../../library/actions.ts";
import { INFO_FIELDS, TAG_FIELDS, infoNumber, tagText } from "../../library/fields.ts";
import { formatDuration, formatMs } from "../../library/format.ts";
import type { MappedQueueTrack, ViewTree } from "../../types.ts";

let {
  tracks = [],
  albumMeta = null
}: {
  tracks?: MappedQueueTrack[];
  albumMeta?: ViewTree | null;
} = $props();

function getDiscDuration(discTracks: MappedQueueTrack[], discNumber: number) {
  const totalMs = discTracks
    .filter((t) => t.discNo === discNumber)
    .reduce((acc, t) => acc + t.durationMs, 0);
  return formatMs(totalMs);
}

async function handleJump(id: string | number) {
  try {
    await runQueueRowJump(id, collection.snapshot.actions, player.hasMpd);
  } catch (error) {
    console.error(error);
  }
}

let isMultiDiscAlbum = $derived(
  albumMeta ? infoNumber(albumMeta.info, INFO_FIELDS.totalDiscs, 1) > 1 : false
);
</script>

<div class="tracklist-container">
  {#each tracks as track, i (track.id)}
    {let showDiscHeader = $derived(
      isMultiDiscAlbum && (i === 0 || track.discNo !== tracks[i - 1].discNo)
    )}

    {#if showDiscHeader}
      <div class={["disc-header-row", { "first-disc": i === 0 }]}>
        <span class="disc-label">Disc {track.discNo}</span>
        <div class="disc-header-right">
          <span class="v-mono disc-duration-label">{getDiscDuration(tracks, track.discNo)}</span>
        </div>
      </div>
    {/if}

    <div
      class={["v-track-row track-row", { active: track.isActive }]}
      role="presentation"
      onclick={(e) => {
        if (e.detail > 1) {
          return;
        }
        void handleJump(track.id);
      }}
    >
      <div class="v-track-body">
        <span class="v-truncate v-track-title track-title">{track.title}</span>
        {#if track.artist && (!albumMeta || track.artist.toLowerCase() !== tagText(albumMeta.tags, TAG_FIELDS.albumartist).toLowerCase())}
          <span class="v-truncate v-track-artist track-artist">{track.artist}</span>
        {/if}
      </div>
      <span class="v-mono v-track-meta track-meta">
        {formatDuration(track.duration)}
      </span>
    </div>
  {/each}
</div>

<style>
.tracklist-container {
  width: 100%;
  display: flex;
  flex-direction: column;
}

.disc-header-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 0;
  margin: 12px 0 8px;
}

.disc-header-row.first-disc {
  margin-top: 0;
}

.disc-header-right {
  display: flex;
  align-items: center;
}

.disc-label {
  display: flex;
  align-items: center;
  padding: 0 12px;
  font-size: 12px;
  font-weight: 500;
  border: 1px solid var(--border-muted);
  border-radius: 8px;
  height: 24px;
  box-sizing: border-box;
  color: var(--text-muted);
}

.disc-duration-label {
  display: flex;
  align-items: center;
  padding: 0 12px;
  font-size: 12px;
  font-weight: 400;
  border: 1px solid var(--border-muted);
  border-radius: 8px;
  height: 24px;
  box-sizing: border-box;
  color: var(--text-muted);
}

.track-row {
  margin: 0;
  padding-left: 14px;
  transition: none !important;
}

.track-row + .track-row {
  margin-top: 4px;
}

.track-title {
  color: var(--text-main);
}

.track-artist {
  color: var(--text-muted);
}

.track-meta {
  color: var(--text-subtle);
}
</style>
