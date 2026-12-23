import { player } from "../modules/player.svelte.ts";
import { view } from "./view.svelte.ts";
import { displayedItem } from "./nowPlaying.ts";
import type { AlbumObjects } from "../types.ts";

/**
 * The album and track the queue view shows. It follows MPD while a track plays
 * and falls back to the first queue entry when MPD stops.
 */
class NowPlaying {
  item = $derived(displayedItem(player));
  mediaId = $derived(this.item?.mediaId ?? null);
  album = $derived(this.mediaId ? view.entityTree("album", this.mediaId) : null);
  imageHash = $derived(this.album?.images?.main?.[0]?.address || "");

  palette = $derived.by(() => {
    const objects = this.album?.objects as AlbumObjects | undefined;
    const background = objects?.colors?.background;

    // Types do not survive the JSON round trip: a `background = "#112233"` typo
    // would reach the shader, which spreads the string into per-character colors.
    return Array.isArray(background) ? background : [];
  });
  hasPalette = $derived(this.palette.length > 0);

  foreground = $derived(
    (this.album?.objects as AlbumObjects | undefined)?.colors?.foreground || null
  );
}

export const nowPlaying = new NowPlaying();
