import { expect, test } from "bun:test";
import { render } from "svelte/server";
import ModalDrawerTracks from "../../../../src/modules/HomeView/ModalDrawer/ModalDrawerTracks.svelte";
import type { TrackNode } from "../../../../src/types.ts";

const tracks: TrackNode[] = [
  {
    tags: { title: "One" },
    location: { kind: "file", path: "/music/A/01.flac", byte_size: 1, mtime: 1 },
    info: {
      tracknumber: 1,
      discnumber: 1,
      duration_formatted: "1:00",
      duration_milliseconds: 60000
    }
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
// This catches a row that renders action buttons or loses its Info fields.
test("shows only the disc controls and leaves track rows unfocused", () => {
  const { body } = render(ModalDrawerTracks, {
    props: {
      tracks: [
        tracks[0],
        {
          ...tracks[0],
          tags: { title: "Two" },
          info: { tracknumber: 2, discnumber: 2, duration_formatted: "2:00" }
        }
      ],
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
  expect(body).toContain("Disc 1");
  expect(body).toContain("Disc 2");
  expect(body).toContain("1:00");
  expect(body).toContain("2:00");
  expect(body).not.toContain('role="button"');
  expect(body).not.toContain("tabindex");
});

// A projected track array keeps its source length with null gaps. A null gap
// renders an empty row instead of dereferencing the missing track.
// This catches a list renderer that crashes or drops later track positions.
test("renders an empty row for a null track gap", () => {
  const { body } = render(ModalDrawerTracks, {
    props: { tracks: [null, tracks[0]], totalDiscs: 1 }
  });
  expect(body).toContain("One");
  expect(body).toContain("1:00");
  expect(body).not.toContain("null");
});
