import { beforeEach, expect, test } from "bun:test";
import { render } from "svelte/server";
import Sidebar from "../../../src/modules/HomeView/Sidebar.svelte";
import { view } from "../../../src/library/view.svelte.ts";
import { sync } from "../../../src/library/sync.svelte.ts";
import {
  resetCollection,
  resetNavigation,
  resetPlayer,
  resetSync
} from "../../support/app-state.ts";
import type { PresetMap, SnapshotWire, WsMessage } from "../../../src/types.ts";

function menuPresets(): PresetMap {
  return {
    library: {
      all: {
        label: "All",
        predicate: { media: "album" },
        presets: [
          ["filter", "owned"],
          ["order", "alpha"],
          ["group", "genre"]
        ]
      },
      second: {
        label: "Second",
        predicate: { media: "album" },
        presets: [["filter", "owned"]]
      }
    },
    filter: { owned: { label: "Owned", predicate: { filter: "owned" } } },
    order: { alpha: { label: "Alpha", sequence: { order: "alpha" } } },
    group: { genre: { label: "Genre", split: [{ facet: "genre" }] } },
    cabinet: {
      main: {
        label: "Main Cabinet",
        presets: [
          ["library", "all"],
          ["order", "alpha"],
          ["group", "genre"]
        ]
      }
    }
  };
}

function initMessage(overrides: Partial<SnapshotWire> = {}): WsMessage {
  return {
    type: "INIT",
    revision: 1,
    media: ["album"],
    filters: ["owned"],
    orders: ["alpha"],
    facets: { genre: ["Rock", "Jazz"] },
    actions: [],
    presets: menuPresets(),
    ...overrides
  };
}

function resetView() {
  view.homeSubView = "libraries";
  view.activeLibrary = null;
  view.activeCabinet = null;
  view.activePreset = null;
  view.presetStates = {};
  view.applyPresetState({
    filter: null,
    order: null,
    reverse: null,
    group: null,
    bucket: null
  });
}

beforeEach(() => {
  resetCollection();
  resetNavigation();
  resetPlayer();
  resetSync();
  resetView();
});

// The sidebar shows every menu the active Preset declares and marks the chosen
// option. A missing label or selection makes the current view state unclear.
test("shows library menu labels and selected options", async () => {
  await view.handleMessage(initMessage());
  view.applyPresetState({
    filter: "owned",
    order: "alpha",
    reverse: true,
    group: "genre",
    bucket: null
  });

  const { body } = render(Sidebar);
  expect(body).toContain("Library");
  expect(body).toContain("Filter");
  expect(body).toContain("Owned");
  expect(body).toContain("Alpha");
  expect(body).toContain("Genre");
  expect(body).toContain("Reverse Order");
  expect(body).toMatch(/class="[^"]*selected[^"]*"[^>]*>Owned/);
  expect(body).toMatch(/class="[^"]*selected[^"]*"[^>]*>Alpha/);
  expect(body).toMatch(/class="[^"]*selected[^"]*"[^>]*>Genre/);
});

// In cabinet mode the cabinet menu shows shelves and the order menu offers
// Original. A missing Original option would hide the default order state.
test("shows cabinet mode menus and selected Original order", async () => {
  view.homeSubView = "cabinets";
  await view.handleMessage(initMessage());

  const { body } = render(Sidebar);
  expect(body).toContain("Main Cabinet");
  expect(body).toContain("All");
  expect(body).toContain("Sort By");
  expect(body).toContain("Alpha");
  expect(body).toContain("Original");
  expect(body).toMatch(/class="[^"]*selected[^"]*"[^>]*>Original/);
});

// Choosing a filter changes the menu button label and marks that option.
// This checks the state path the menu option calls.
test("updates the filter label and selected option after a choice", async () => {
  await view.handleMessage(initMessage());
  sync.isReady = true;
  view.setPresetFilter("owned");

  const { body } = render(Sidebar);
  expect(body).toContain("Owned");
  expect(body).toMatch(/class="[^"]*selected[^"]*"[^>]*>Owned/);
});
