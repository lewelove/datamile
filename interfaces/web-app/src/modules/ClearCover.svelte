<script lang="ts">
/**
 * One cover image at the given box size.
 *
 * The caller owns the URL, because each view asks for different pixels: the
 * drawer wants a viewport-sized derivative, the queue wants the master pixels.
 * `hash` names the image behind that URL, and the key below uses it: a new size
 * for the same image then updates the element in place and keeps the old pixels
 * on screen until the new ones arrive.
 */
let {
  hash = "",
  srcUrl = "",
  width,
  height
}: { hash?: string; srcUrl?: string; width: number; height: number } = $props();

let loadedUrl = $state("");
let showImage = $derived(Boolean(srcUrl) && loadedUrl === srcUrl);
</script>

<div
  class={["clear-cover-wrapper", { "has-image": showImage }]}
  style:width="{width}px"
  style:height="{height}px"
>
  {#if srcUrl}
    {#key hash}
      <img
        src={srcUrl}
        class="cover-image"
        alt=""
        draggable="false"
        onload={() => (loadedUrl = srcUrl)}
        onerror={() => (loadedUrl = "")}
      />
    {/key}
  {:else}
    <div class="empty-cover"></div>
  {/if}
</div>

<style>
.clear-cover-wrapper {
  position: relative;
  overflow: visible;
  display: flex;
  align-items: center;
  justify-content: center;
}

.clear-cover-wrapper.has-image {
  box-shadow: var(--album-cover-shadow);
}

.cover-image {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.empty-cover {
  width: 100%;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
}
</style>
