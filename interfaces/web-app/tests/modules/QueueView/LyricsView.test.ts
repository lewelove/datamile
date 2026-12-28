import { expect, test } from "bun:test";
import { render } from "svelte/server";
import LyricsView from "../../../src/modules/QueueView/LyricsView.svelte";
import type { TrackNode } from "../../../src/types.ts";

// Instrumental state comes from `info.instrumental` and hides any text lyrics.
// This catches a display that reads an instrumental tag or still prints lyrics.
test("shows the instrumental message from track info", () => {
  const track: TrackNode = {
    tags: { title: "Track", lyrics: "hello lyrics" },
    info: { instrumental: true }
  };
  const { body } = render(LyricsView, { props: { track } });
  expect(body).toContain("INSTRUMENTAL");
  expect(body).not.toContain("hello lyrics");
});

// Synced lyrics win over unsynced lyrics, and both come from scalar tag text.
// This catches a lyric reader that picks the wrong tag or keeps LRC markers.
test("reads synced text lyrics before unsynced lyrics", () => {
  const track: TrackNode = {
    tags: {
      lyrics: "[ar:Artist]\n[00:01.00] synced line",
      unsynced_lyrics: "plain line"
    }
  };
  const { body } = render(LyricsView, { props: { track } });
  expect(body).toContain("synced line");
  expect(body).not.toContain("plain line");
  expect(body).not.toContain("[ar:Artist]");
});

// A null tags field or a list tag reads as empty lyrics, and a non-boolean
// instrumental value does not show the instrumental message.
// This catches a display that prints null, joins a list tag, or coerces a flag.
test("treats null lyrics and non-boolean instrumental values as empty", () => {
  const track: TrackNode = {
    tags: { lyrics: ["first", "second"] },
    info: { instrumental: "true" }
  };
  const { body } = render(LyricsView, { props: { track } });
  expect(body).not.toContain("INSTRUMENTAL");
  expect(body).not.toContain("first");
  expect(body).not.toContain("null");

  const nullTrack: TrackNode = { tags: null, info: null };
  const nullBody = render(LyricsView, { props: { track: nullTrack } }).body;
  expect(nullBody).not.toContain("INSTRUMENTAL");
  expect(nullBody).not.toContain("null");
});
