<script lang="ts">
import { fade, type FadeParams } from "svelte/transition";
import { cubicOut } from "svelte/easing";
import { view } from "../../../library/view.svelte.ts";
import { collection } from "../../../library/collection.svelte.ts";
import { tracksOf } from "../../../library/tracks.ts";
import { imageUrl, executeAction, updateMedia } from "../../../api.ts";
import {
  PLAYBACK_ACTIONS,
  entityTargets,
  playbackControlsAvailable,
  runAlbumPlaybackAction,
  runDiscPlaybackAction,
  runTrackPlaybackAction,
  type AlbumPlaybackAction,
  type DiscPlaybackAction,
  type TrackPlaybackAction
} from "../../../library/actions.ts";
import { entityArtist, entityTitle } from "../../../library/presets.ts";
import ClearCover from "../../ClearCover.svelte";
import ModalDrawerTracks from "./ModalDrawerTracks.svelte";
import { player } from "../../player.svelte.ts";
import type { FullAlbum } from "../../../types.ts";

let {
  album,
  media = "album",
  onclose
}: { album: FullAlbum; media?: string; onclose: () => void } = $props();

let windowWidth = $state(typeof window !== "undefined" ? window.innerWidth : 1280);
let leftColumnWidth = $derived(Math.round(0.36 * windowWidth));

let albumData = $derived(album.album || Object.values(album)[0] || {});
let albumId = $derived(albumData.id || "");

// One entry per album control the config may declare. The name, icon, and
// fallback label live together so the buttons cannot drift apart.
const ACTION_BUTTONS = [
  { name: "open_folder", icon: "folder", fallback: "Open Local Folder" },
  { name: "open_anchor_manifest", icon: "edit_document", fallback: "Open Manifest" },
  { name: "open_lock", icon: "code", fallback: "Open Data Object" },
  { name: "open_terminal", icon: "terminal_2", fallback: "Open Terminal" }
];
let albumTracks = $derived(tracksOf(albumData));
let infoData = $derived(albumData.objects?.info || {});

let imageHash = $derived(albumData.images?.main?.[0]?.address || "");
let title = $derived(entityTitle(albumData.tags, "Untitled"));
let artist = $derived(entityArtist(albumData.tags, "Unknown"));
let dateString = $derived(String(albumData.tags?.date || ""));

let discCount = $derived(Number(infoData.total_discs) || 1);
let trackCount = $derived(Number(infoData.total_tracks) || 0);
let durationStr = $derived(infoData.duration_formatted || "--:--");
let available = $derived(playbackControlsAvailable(collection.actions, player.hasMpd));

let coverSize = $derived(leftColumnWidth - 64);

/**
 * The drawer cover is viewport-sized and stays in memory on the daemon. It is
 * not cached on disk, because a resize would leave a file behind for every
 * width the window happened to have.
 */
let coverUrl = $derived(
  coverSize > 0
    ? imageUrl(imageHash, {
        size: Math.round(coverSize * (window.devicePixelRatio || 1)),
        filter: "catmullrom"
      })
    : ""
);

let isReady = $state(false);

$effect(() => {
  if (!coverUrl) {
    isReady = true;
    return;
  }

  const img = new Image();
  img.src = coverUrl;
  img.decode().finally(() => {
    isReady = true;
  });
});

function fadeIf(node: Element, params: FadeParams) {
  if (view.isFocusInstant) {
    return { duration: 0, css: () => "" };
  }
  return fade(node, params);
}

async function runAlbumAction(name: AlbumPlaybackAction) {
  if (!albumId) {
    return;
  }
  try {
    await runAlbumPlaybackAction(name, albumId);
  } catch (error) {
    console.error(error);
  }
}

async function runDiscAction(name: DiscPlaybackAction, disc: number) {
  if (!albumId) {
    return;
  }
  try {
    await runDiscPlaybackAction(name, albumId, disc);
  } catch (error) {
    console.error(error);
  }
}

async function runTrackAction(name: TrackPlaybackAction, index: number) {
  if (!albumId) {
    return;
  }
  try {
    await runTrackPlaybackAction(name, albumId, albumData, index);
  } catch (error) {
    console.error(error);
  }
}

async function handleUpdate() {
  try {
    await updateMedia(media, albumId);
  } catch (error) {
    console.error(error);
  }
}

function handleBackdropClick(e: MouseEvent) {
  if (e.target === e.currentTarget) {
    onclose();
  }
}
</script>

<svelte:window bind:innerWidth={windowWidth} />

{#if isReady}
  <div
    class="modal-backdrop"
    onclick={handleBackdropClick}
    role="presentation"
    in:fadeIf={{ duration: 200, easing: cubicOut }}
    out:fade={{ duration: 50, easing: cubicOut }}
  >
    <div class="modal-chassis v-panel">
      <div class="modal-content">
        <div class="column-left">
          <div class="cover-container" style:height="{coverSize}px">
            <ClearCover hash={imageHash} srcUrl={coverUrl} width={coverSize} height={coverSize} />
          </div>

          <div class="meta-container">
            <h2 class="album-title">{title}</h2>
            <h3 class="album-artist">{artist}</h3>

            {#if dateString}
              <span class="v-mono meta-date">{dateString}</span>
            {/if}

            <div class="meta-stack">
              <div class="v-mono meta-row">
                <span class="v-truncate meta-val">{durationStr}</span>

                {#if discCount > 1}
                  <span class="meta-sep">•</span>
                  <span class="v-truncate meta-val">{discCount} Discs</span>
                {/if}

                <span class="meta-sep">•</span>
                <span class="v-truncate meta-val">{trackCount} Tracks</span>
              </div>
            </div>
          </div>
        </div>

        <div class="column-right">
          <div class="button-bar">
            <div class="bar-group">
              <button
                type="button"
                class="v-btn-icon icon-btn"
                onclick={handleUpdate}
                title="Update Album"
              >
                <span class="icon">refresh</span>
              </button>
              {#each ACTION_BUTTONS as action (action.name)}
                {#if albumId && collection.hasAction(action.name)}
                  <button
                    type="button"
                    class="v-btn-icon icon-btn"
                    onclick={() =>
                      executeAction(action.name, entityTargets(media, albumId)).catch(() => {})}
                    title={collection.actionLabel(action.name) || action.fallback}
                  >
                    <span class="icon">{action.icon}</span>
                  </button>
                {/if}
              {/each}
            </div>

            <div class="bar-group right">
              {#if available.queueAlbum}
                <button
                  type="button"
                  class="v-btn-icon icon-btn"
                  onclick={() => void runAlbumAction(PLAYBACK_ACTIONS.queueAlbum)}
                  title="Queue Album"
                >
                  <span class="icon">playlist_add</span>
                </button>
              {/if}
              {#if available.playAlbum}
                <button
                  type="button"
                  class="v-btn-icon icon-btn"
                  onclick={() => void runAlbumAction(PLAYBACK_ACTIONS.playAlbum)}
                  title="Play Album"
                >
                  <span class="icon filled">play_arrow</span>
                </button>
              {/if}
            </div>
          </div>
          <div class="tracks-scroll-area">
            <ModalDrawerTracks
              tracks={albumTracks}
              totalDiscs={infoData.total_discs}
              albumArtist={artist}
              onplay={available.playTrack
                ? (index) => void runTrackAction(PLAYBACK_ACTIONS.playTrack, index)
                : undefined}
              onplaydisc={available.playDisc
                ? (disc) => void runDiscAction(PLAYBACK_ACTIONS.playDisc, disc)
                : undefined}
              onqueuedisc={available.queueDisc
                ? (disc) => void runDiscAction(PLAYBACK_ACTIONS.queueDisc, disc)
                : undefined}
            />
          </div>
        </div>
      </div>
    </div>
  </div>
{/if}

<style>
.button-bar {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  gap: 8px;
  padding-bottom: 12px;
  border-bottom: 1px solid var(--border-muted);
  width: 100%;
}

.bar-group {
  display: flex;
  align-items: center;
  gap: 8px;
}

.bar-group.right {
  margin-left: auto;
}

.modal-backdrop {
  position: fixed;
  inset: 0;
  background-color: var(--bg-modal-backdrop);
  backdrop-filter: blur(2px);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 1000;
}

.modal-chassis {
  height: 88vh;
  width: 80vw;
}

.modal-content {
  display: grid;
  grid-template-columns: 45% 55%;
  grid-template-rows: 100%;
  height: 100%;
  width: 100%;
  min-height: 0;
}

.column-left {
  display: flex;
  flex-direction: column;
  padding: 32px;
  background-color: var(--bg-modal-left);
  min-width: 0;
  min-height: 0;
  box-sizing: border-box;
}

.cover-container {
  width: 100%;
  flex-shrink: 0;
  background-color: transparent;
  overflow: visible;
}

.meta-container {
  margin-top: 16px;
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}

.album-title {
  margin: 0;
  font-size: 25px;
  font-weight: 400;
  color: var(--text-main);
  overflow-wrap: break-word;
}

.album-artist {
  margin: 5px 0 0;
  font-size: 20px;
  font-weight: 400;
  color: var(--text-muted);
  overflow-wrap: break-word;
}

.meta-stack {
  margin-top: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.meta-row,
.meta-date {
  display: flex;
  align-items: center;
  font-size: 16px;
  color: var(--text-muted);
  gap: 12px;
}

.meta-date {
  margin: 12px 0 0;
  overflow: hidden;
  text-overflow: ellipsis;
}

.meta-sep {
  color: var(--text-subtle);
  font-size: 12px;
  flex-shrink: 0;
}

.column-right {
  display: flex;
  flex-direction: column;
  padding: 32px;
  min-width: 0;
  min-height: 0;
  height: 100%;
  box-sizing: border-box;
  background-color: var(--bg-modal-right);
}

.icon-btn {
  width: 32px;
  height: 32px;
  border-radius: 16px;
}

.tracks-scroll-area {
  position: relative;
  flex: 1;
  overflow-y: scroll;
  min-height: 0;
  background-color: var(--bg-panel);
  transform: translateZ(0);
  border-bottom: 1px solid var(--border-muted);
  padding: 12px 0;
  scrollbar-width: none;
  mask-image: linear-gradient(
    to bottom,
    transparent 0,
    black 12px,
    black calc(100% - 12px),
    transparent 100%
  );
}

.tracks-scroll-area::-webkit-scrollbar {
  width: 0;
}
</style>
