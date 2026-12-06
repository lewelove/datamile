<script lang="ts">
import { imageUrl } from "../../api.ts";
import ClearCover from "../ClearCover.svelte";

let { imageHash = "", width = 0 }: { imageHash?: string; width?: number } = $props();

/**
 * The queue cover asks for the master pixels, with no size and no cache: the
 * daemon converts them to BMP in memory. `width` only sizes the box, so a
 * window resize never asks the daemon for another render.
 */
let coverUrl = $derived(imageUrl(imageHash));
</script>

<div class="cover-wrapper">
  <div class="cover-panel">
    <div class="cover-absolute-wrapper">
      {#if width > 0}
        <ClearCover hash={imageHash} srcUrl={coverUrl} {width} height={width} />
      {/if}
    </div>
  </div>
</div>

<style>
.cover-wrapper {
  height: 100%;
  max-height: 100%;
  max-width: 60vw;
  display: flex;
  justify-content: center;
  align-items: center;
  position: relative;
  z-index: 10;
  transition: background-color 0.3s ease;
  box-sizing: border-box;
  padding: 20px 0;
  box-shadow: none;
}

.cover-panel {
  height: 100%;
  max-width: 100%;
  aspect-ratio: 1 / 1;
  position: relative;
  box-sizing: border-box;
  background: none;
  padding: 0;
}

.cover-absolute-wrapper {
  position: absolute;
  inset: 0;
  display: flex;
  align-items: center;
  justify-content: center;
}
</style>
