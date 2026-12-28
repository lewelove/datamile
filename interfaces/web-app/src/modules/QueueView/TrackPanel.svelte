<script lang="ts">
import { player } from "../player.svelte.ts";
import { nowPlaying } from "../../library/nowPlaying.svelte.ts";
import { view } from "../../library/view.svelte.ts";
import { tracksOf } from "../../library/tracks.ts";
import { INFO_FIELDS, infoNumber, infoText } from "../../library/fields.ts";
import { formatClock, formatMs } from "../../library/format.ts";
import PanelShell from "./PanelShell.svelte";
import QueueHeader from "./QueueHeader.svelte";
import LyricsView from "./LyricsView.svelte";
import PlayerControls from "./PlayerControls.svelte";

let displayed = $derived(nowPlaying.item);
let currentFile = $derived(displayed?.file ?? null);
let activeId = $derived(displayed?.mediaId ?? null);
let activeTrackIdx = $derived(displayed?.nodeIndex ?? null);

let fullAlbum = $derived(activeId ? view.entityTree("album", activeId) : null);
let currentTrackFull = $derived(
  activeTrackIdx !== null ? (tracksOf(fullAlbum)[activeTrackIdx] ?? null) : null
);

let title = $derived(displayed?.title ?? "");
let artist = $derived(displayed?.artist ?? "");
let duration = $derived(displayed?.durationSeconds || player.duration || 0);

let trackDuration = $derived.by(() => {
  const infoMs = infoNumber(currentTrackFull?.info, INFO_FIELDS.durationMs, -1);
  if (infoMs >= 0) {
    return formatMs(infoMs);
  }
  return duration > 0 ? formatClock(duration) : "";
});

let trackFormat = $derived.by(() => {
  const filePath = currentTrackFull?.location?.path || currentFile || "";
  const cleanPath = filePath.split("?")[0].split("#")[0];
  const dotIndex = cleanPath.lastIndexOf(".");
  if (dotIndex !== -1 && dotIndex < cleanPath.length - 1) {
    const ext = cleanPath.slice(dotIndex + 1);
    if (ext.length <= 5) {
      return ext.toUpperCase();
    }
  }
  const enc = infoText(currentTrackFull?.info, INFO_FIELDS.encoding);
  if (enc) {
    if (enc.toLowerCase() === "mpeg") return "MP3";
    return enc.toUpperCase();
  }
  return "";
});
</script>

<PanelShell side="left">
  <div class="track-panel">
    <QueueHeader top={title} middle={artist} bottomLeft={trackFormat} bottomRight={trackDuration} />
    <LyricsView track={currentTrackFull} file={currentFile} />
    <PlayerControls />
  </div>
</PanelShell>

<style>
.track-panel {
  width: 100%;
  height: 100%;
  background-color: transparent;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
</style>
