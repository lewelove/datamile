<script lang="ts">
import type { TrackNode } from "../../../types.ts";
import { INFO_FIELDS, TAG_FIELDS, infoNumber, infoText, tagText } from "../../../library/fields.ts";
import { trackDiscNumber, trackDiscOption } from "../../../library/tracks.ts";
import { formatDuration, formatMs } from "../../../library/format.ts";

let {
  tracks = [],
  totalDiscs = 1,
  albumArtist = "",
  onplay,
  onplaydisc,
  onqueuedisc
}: {
  tracks?: (TrackNode | null)[];
  totalDiscs?: number;
  albumArtist?: string;
  onplay?: (index: number) => void;
  onplaydisc?: (disc: string) => void;
  onqueuedisc?: (disc: string) => void;
} = $props();

let multiDisc = $derived((totalDiscs ?? 1) > 1);

function discDuration(discNumber: number): string {
  const totalMs = tracks.reduce((total, track) => {
    if (!track || trackDiscNumber(track) !== discNumber) {
      return total;
    }
    return total + infoNumber(track.info, INFO_FIELDS.durationMilliseconds, 0);
  }, 0);
  return formatMs(totalMs);
}

function trackKey(track: TrackNode | null, index: number): string | number {
  if (!track) {
    return `empty-${index}`;
  }
  return (
    track.id ??
    `${infoText(track.info, INFO_FIELDS.discNumber)}-${infoText(track.info, INFO_FIELDS.trackNumber)}-${index}`
  );
}

function stop(event: Event) {
  event.stopPropagation();
}
</script>

<div class="tracks-list">
  {#each tracks as track, i (trackKey(track, i))}
    {#if track}
      {#if multiDisc && (i === 0 || tracks[i - 1] === null || trackDiscNumber(track) !== trackDiscNumber(tracks[i - 1]))}
        {#if i > 0}
          <div class="disc-separator"></div>
        {/if}
        <div class="disc-header-row">
          <span class="disc-label">Disc {trackDiscNumber(track)}</span>

          <div class="disc-header-right">
            <span class="v-mono disc-duration-label">{discDuration(trackDiscNumber(track))}</span>
            {#if onqueuedisc}
              <button
                type="button"
                class="v-btn-icon disc-play-btn"
                onclick={(event) => {
                  stop(event);
                  onqueuedisc?.(trackDiscOption(track));
                }}
                title="Queue Disc {trackDiscNumber(track)}"
              >
                <span class="icon disc-play-icon">playlist_add</span>
              </button>
            {/if}
            {#if onplaydisc}
              <button
                type="button"
                class="v-btn-icon disc-play-btn"
                onclick={(event) => {
                  stop(event);
                  onplaydisc?.(trackDiscOption(track));
                }}
                title="Play Disc {trackDiscNumber(track)}"
              >
                <span class="icon filled disc-play-icon">play_arrow</span>
              </button>
            {/if}
          </div>
        </div>
      {/if}

      <div class="v-track-row track-row" role="presentation" ondblclick={() => onplay?.(i)}>
        <span class="v-mono v-track-index track-index">
          {infoText(track.info, INFO_FIELDS.trackNumber)}
        </span>
        <div class="v-track-body track-body">
          <span class="v-truncate v-track-title track-title">
            {tagText(track.tags, TAG_FIELDS.title)}
          </span>
          {#if tagText(track.tags, TAG_FIELDS.artist) && albumArtist && tagText(track.tags, TAG_FIELDS.artist).toLowerCase() !== albumArtist.toLowerCase()}
            <span class="v-truncate v-track-artist track-artist">
              {tagText(track.tags, TAG_FIELDS.artist)}
            </span>
          {/if}
        </div>
        <span class="v-mono v-track-meta track-meta">
          {formatDuration(infoText(track.info, INFO_FIELDS.durationFormatted) || undefined)}
        </span>
      </div>
    {:else}
      <div class="v-track-row track-row" role="presentation"></div>
    {/if}
  {/each}
</div>

<style>
.tracks-list {
  display: flex;
  flex-direction: column;
  width: 100%;
  background-color: transparent;
  box-sizing: border-box;
}

.track-row + .track-row {
  margin-top: 4px;
}

.disc-separator {
  height: 1px;
  background-color: var(--border-muted);
  margin: 12px 0;
  width: 100%;
}

.disc-header-row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  user-select: none;
  margin-bottom: 8px;
}

.disc-header-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

.disc-label,
.disc-duration-label {
  display: flex;
  align-items: center;
  padding: 0 12px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-subtle);
  background-color: transparent;
  border: 1px solid var(--border-muted);
  border-radius: 8px;
  height: 24px;
  box-sizing: border-box;
}

.disc-duration-label {
  font-weight: 400;
}

.disc-play-btn {
  width: 32px;
  height: 24px;
  border-radius: 18px;
}

.disc-play-icon {
  font-size: 14px;
}

.track-index {
  color: var(--text-subtle);
}

.track-title {
  word-break: keep-all;
  overflow-wrap: break-word;
  color: var(--text-main);
}

.track-artist {
  color: var(--text-muted);
}

.track-meta {
  color: var(--text-subtle);
}
</style>
