import { beforeEach, expect, test } from "bun:test";
import { render } from "svelte/server";
import TracklistView from "./TracklistView.svelte";
import { collection } from "../../library/collection.svelte.ts";
import { applySession } from "../player.svelte.ts";
import { emptyMpdSession } from "../../test-fixtures.ts";
import type { MappedQueueTrack } from "../../types.ts";

const track: MappedQueueTrack = {
  id: 7,
  file: "/music/A/01.flac",
  isActive: false,
  trackNo: 1,
  discNo: 1,
  duration: "1:00",
  durationMs: 60000,
  title: "One",
  artist: "Artist",
  albumId: "A"
};

beforeEach(() => {
  applySession(null, 0, 0);
  collection.actions = [];
});

// A queue row is clickable without taking keyboard focus. A jump call still
// checks the declared Action and MPD state before it posts to /api/x.
test("renders a queue row without keyboard focus", () => {
  applySession(emptyMpdSession(), 1, 0);
  collection.actions = ["jump"];
  const { body } = render(TracklistView, { props: { tracks: [track] } });
  expect(body).toContain('role="presentation"');
  expect(body).toContain("One");
  expect(body).not.toContain('role="button"');
  expect(body).not.toContain("tabindex");
});
