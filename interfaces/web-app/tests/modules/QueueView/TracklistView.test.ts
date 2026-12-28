import { beforeEach, expect, test } from "bun:test";
import { render } from "svelte/server";
import TracklistView from "../../../src/modules/QueueView/TracklistView.svelte";
import { applySession } from "../../../src/modules/player.svelte.ts";
import { emptyMpdSession } from "../../support/fixtures.ts";
import { resetCollection, resetPlayer, setCollectionActions } from "../../support/app-state.ts";
import type { MappedQueueTrack, ViewTree } from "../../../src/types.ts";

const track: MappedQueueTrack = {
  id: 7,
  file: "/music/A/01.flac",
  isActive: false,
  trackNo: "1",
  discNo: 1,
  duration: "1:00",
  durationMs: 60000,
  title: "One",
  artist: "Artist",
  albumId: "A"
};

beforeEach(() => {
  resetPlayer();
  resetCollection();
});

// A queue row is clickable without taking keyboard focus. A jump call still
// checks the declared Action and MPD state before it posts to /api/x.
test("renders a queue row without keyboard focus", () => {
  applySession(emptyMpdSession(), 1, 0);
  setCollectionActions(["jump"]);
  const { body } = render(TracklistView, { props: { tracks: [track] } });
  expect(body).toContain('role="presentation"');
  expect(body).toContain("One");
  expect(body).not.toContain('role="button"');
  expect(body).not.toContain("tabindex");
});

// An unowned row keeps its place and shows the Entity field placeholder.
// A missing placeholder branch would leave an unowned row looking empty.
test("renders placeholders for an unowned queue row", () => {
  applySession(emptyMpdSession(), 1, 0);
  setCollectionActions(["jump"]);
  const unowned: MappedQueueTrack = {
    ...track,
    title: "—",
    artist: "—",
    albumId: null
  };
  const { body } = render(TracklistView, { props: { tracks: [unowned] } });
  expect(body).toContain('role="presentation"');
  expect(body).toContain("—");
  expect(body).toContain("1:00");
});

// An owned row with no tree keeps its row and session duration while its title
// and artist fields stay empty. An artist span would show a placeholder or
// borrow session text.
test("renders an owned queue row with empty display fields and session duration", () => {
  applySession(emptyMpdSession(), 1, 0);
  setCollectionActions(["jump"]);
  const ownedWithoutTree: MappedQueueTrack = {
    ...track,
    title: "",
    artist: "",
    trackNo: "",
    albumId: "album-a"
  };
  const { body } = render(TracklistView, { props: { tracks: [ownedWithoutTree] } });
  expect(body).toContain('role="presentation"');
  expect(body).toContain("1:00");
  expect(body).not.toContain("track-artist");
});

// A multi-disc queue album reads total_discs from album info and shows one
// disc header for each disc group.
test("shows disc headers from album info total_discs", () => {
  applySession(emptyMpdSession(), 1, 0);
  setCollectionActions(["jump"]);
  const albumMeta: ViewTree = {
    tags: { album: "A", albumartist: "Artist" },
    info: { total_discs: 2, duration_formatted: "2:00" }
  };
  const tracks: MappedQueueTrack[] = [
    track,
    { ...track, id: 8, discNo: 2, title: "Two", duration: "2:00", durationMs: 120000 }
  ];
  const { body } = render(TracklistView, { props: { tracks, albumMeta } });
  expect(body).toContain("Disc 1");
  expect(body).toContain("Disc 2");
  expect(body).toContain("2:00");
});
