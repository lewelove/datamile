import { player } from "../modules/player.svelte.ts";
import { collection } from "./collection.svelte.ts";
import { displayedItem } from "./nowPlaying.ts";

/**
 * The album and track the queue view shows. It follows MPD while a track plays
 * and falls back to the first queue entry when MPD stops.
 */
class NowPlaying {
  item = $derived(displayedItem(player));
  mediaId = $derived(this.item?.mediaId ?? null);
  album = $derived(this.mediaId ? (collection.dict[this.mediaId] ?? null) : null);
  fullAlbum = $derived(this.mediaId ? (collection.fullAlbumCache[this.mediaId] ?? null) : null);
  imageHash = $derived(this.album?.images?.main?.[0]?.address || "");

  palette = $derived.by(() => {
    const background =
      this.fullAlbum?.album?.objects?.colors?.background ?? this.album?.objects?.colors?.background;

    // Types do not survive the JSON round trip: a `background = "#112233"` typo
    // would reach the shader, which spreads the string into per-character colors.
    return Array.isArray(background) ? background : [];
  });
  hasPalette = $derived(this.palette.length > 0);

  foreground = $derived(
    this.fullAlbum?.album?.objects?.colors?.foreground ||
      this.album?.objects?.colors?.foreground ||
      null
  );
}

export const nowPlaying = new NowPlaying();
