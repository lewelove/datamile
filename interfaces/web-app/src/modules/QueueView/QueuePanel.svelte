<script lang="ts">
import { player } from "../player.svelte.ts";
import { view } from "../../library/view.svelte.ts";
import { nowPlaying } from "../../library/nowPlaying.svelte.ts";
import { queueTrack } from "../../library/nowPlaying.ts";
import PanelShell from "./PanelShell.svelte";
import QueueHeader from "./QueueHeader.svelte";
import TracklistView from "./TracklistView.svelte";
import type { AlbumObjects, QueueGroup } from "../../types.ts";

let mappedTracks = $derived(
  player.queue.map((item) =>
    queueTrack(item, nowPlaying.item?.file ?? null, (media, id) => view.entityTree(media, id))
  )
);

let groupedQueue = $derived.by(() => {
  const groups: QueueGroup[] = [];
  mappedTracks.forEach((track) => {
    if (groups.length === 0 || groups[groups.length - 1].albumId !== track.albumId) {
      const albumMeta = track.albumId ? view.entityTree("album", track.albumId) : null;
      groups.push({
        albumId: track.albumId,
        albumMeta,
        tracks: [track]
      });
    } else {
      groups[groups.length - 1].tracks.push(track);
    }
  });
  return groups;
});
</script>

<PanelShell side="right">
  <div class="queue-panel">
    <div class="queue-scroll">
      {#each groupedQueue as group, groupIdx (group.tracks[0]?.id ?? groupIdx)}
        {#if group.albumMeta}
          <QueueHeader
            top={String(group.albumMeta.tags?.album ?? "")}
            middle={String(group.albumMeta.tags?.albumartist ?? "")}
            bottomLeft={String(group.albumMeta.tags?.date || "").substring(0, 4)}
            bottomRight={String(
              (group.albumMeta.objects as AlbumObjects | undefined)?.info?.duration_formatted ?? ""
            )}
          />
        {/if}
        <TracklistView tracks={group.tracks} albumMeta={group.albumMeta} />
      {/each}
    </div>
  </div>
</PanelShell>

<style>
.queue-panel {
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  box-sizing: border-box;
  background-color: transparent;
  min-height: 0;
  overflow: hidden;
}

.queue-scroll {
  flex: 1;
  overflow-y: auto;
  min-height: 0;
}

.queue-scroll::-webkit-scrollbar {
  width: 0;
}
</style>
