import { expect, test } from "bun:test";
import { render } from "svelte/server";
import ModalDrawerTracks from "../../../../src/modules/HomeView/ModalDrawer/ModalDrawerTracks.svelte";
import type { TrackNode } from "../../../../src/types.ts";

const tracks: TrackNode[] = [
  {
    tags: { title: "One", tracknumber: 1, discnumber: 1 },
    location: { kind: "file", path: "/music/A/01.flac", byte_size: 1, mtime: 1 },
    objects: { info: { duration_formatted: "1:00" } }
  }
];

// Without disc callbacks the disc controls stay hidden, so an undeclared
// Action or missing MPD leaves no clickable dead control.
test("hides disc controls without callbacks", () => {
  const { body } = render(ModalDrawerTracks, { props: { tracks, totalDiscs: 2 } });
  expect(body).not.toContain("Play Disc");
  expect(body).not.toContain("Queue Disc");
});

// Disc callbacks render only the disc controls. Track rows have no action
// buttons and no keyboard focus. Double-click still carries the track index.
test("shows only the disc controls and leaves track rows unfocused", () => {
  const { body } = render(ModalDrawerTracks, {
    props: {
      tracks: [tracks[0], { ...tracks[0], tags: { title: "Two", discnumber: 2 } }],
      totalDiscs: 2,
      onplay: () => {},
      onplaydisc: () => {},
      onqueuedisc: () => {}
    }
  });
  expect(body).not.toContain("Play Track");
  expect(body).not.toContain("Queue Track");
  expect(body).toContain("Play Disc");
  expect(body).toContain("Queue Disc");
  expect(body).not.toContain('role="button"');
  expect(body).not.toContain("tabindex");
});
