import { describe, expect, test } from "bun:test";
import {
  ROW_BRANCHES,
  asPresetRef,
  cardsFromView,
  containerChildren,
  entityViewRequest,
  groupIndices,
  groupTree,
  logicFromMessage,
  menuItems,
  normalizePresetState,
  presetLabel,
  presetsFromMessage,
  presetsWithRole,
  rowsForGroup,
  viewRequest
} from "./presets.ts";
import type { LogicWire, PresetMap, ViewResponse, WsMessage } from "../types.ts";

const logic: LogicWire = {
  filters: { owned: { label: "Owned" }, recent: { label: "Recent" } },
  groupers: {
    genre: { label: "Genre", groups: ["Rock", "Jazz"] },
    year: { label: "Year", groups: ["2001", "2002"] }
  },
  orders: { alpha: { label: "A-Z" }, year: { label: "Year" } }
};

const presets: PresetMap = {
  library: {
    all: {
      label: "All",
      set: { media: "album" },
      sequence: { reverse: false }
    }
  },
  shelf: {
    ambient: {
      label: "Ambient 50",
      set: { filter: "owned" },
      sequence: { order: "alpha", reverse: false },
      filters: ["recent", "owned"],
      orders: ["year", "alpha"],
      groupers: ["year", "genre"]
    },
    recent: { set: true, sequence: { reverse: false } }
  },
  cabinet: {
    music: {
      label: "Music",
      set: true,
      sequence: { reverse: false },
      presets: [
        ["shelf", "ambient"],
        ["shelf", "recent"]
      ]
    }
  }
};

const view: ViewResponse = {
  targets: [
    {
      media: "album",
      id: "Artist - Alpha",
      tree: {
        tags: { album: "Alpha", albumartist: "Artist" },
        images: {
          main: [
            {
              address: "abc",
              width: 1,
              height: 1,
              source: { file: { path: "/lib/a/cover.png", byte_size: 1, mtime: 1 } }
            }
          ]
        },
        objects: { info: { total_tracks: 2 } }
      }
    },
    {
      media: "album",
      id: "Artist - Zeta",
      tree: { tags: { album: "Zeta", albumartist: "Artist" } }
    }
  ],
  groups: [
    {
      group: "Rock",
      indices: [1],
      groups: [{ group: "2001", indices: [1] }]
    },
    { group: "Jazz", indices: [0] }
  ]
};

describe("logic and presets from the wire", () => {
  // INIT carries both maps, so the client never reads a legacy manifest.
  test("reads logic and presets from INIT", () => {
    const message: WsMessage = { type: "INIT", logic, presets };
    expect(logicFromMessage(message)).toEqual(logic);
    expect(presetsFromMessage(message)).toEqual(presets);
  });

  // LOGIC_UPDATE replaces both maps, so a reload never keeps stale Presets.
  test("replaces logic and presets from LOGIC_UPDATE", () => {
    const next: PresetMap = { shelf: { fresh: { set: false, sequence: { reverse: true } } } };
    const message: WsMessage = { type: "LOGIC_UPDATE", logic, presets: next };
    expect(presetsFromMessage(message)).toEqual(next);
    expect(presetsFromMessage(message)?.["shelf"]?.["ambient"]).toBeUndefined();
    expect(logicFromMessage(message)).toEqual(logic);
  });
});

describe("preset navigation", () => {
  // A container renders its child references in the declared order.
  test("container children keep the declared order", () => {
    expect(containerChildren(presets, ["cabinet", "music"]).map((entry) => entry.label)).toEqual([
      "Ambient 50",
      "recent"
    ]);
  });

  // The role menus list every Preset of that role in wire order.
  test("presets of one role keep their wire order", () => {
    expect(presetsWithRole(presets, "library").map((entry) => entry.ref)).toEqual([
      ["library", "all"]
    ]);
    expect(presetsWithRole(presets, "cabinet").map((entry) => entry.ref)).toEqual([
      ["cabinet", "music"]
    ]);
    expect(presetsWithRole(presets, "shelf").map((entry) => entry.label)).toEqual([
      "Ambient 50",
      "recent"
    ]);
  });

  // A saved Preset reference is accepted only as two strings.
  test("a preset reference is a two-string pair", () => {
    expect(asPresetRef(["library", "all"])).toEqual(["library", "all"]);
    expect(asPresetRef("all_albums")).toBeNull();
    expect(asPresetRef(["library"])).toBeNull();
    expect(asPresetRef(["library", 1])).toBeNull();
  });

  // A query Preset shows its label, or its name when it declares none.
  test("preset label falls back to the name", () => {
    expect(presetLabel("ambient", presets["shelf"]["ambient"])).toBe("Ambient 50");
    expect(presetLabel("recent", presets["shelf"]["recent"])).toBe("recent");
  });

  // Menus follow the Preset's option lists in declared order, not name order.
  test("menus keep the declared option order", () => {
    const ambient = presets["shelf"]["ambient"];
    expect(menuItems(logic, ambient, "filters")).toEqual([
      { key: "recent", label: "Recent" },
      { key: "owned", label: "Owned" }
    ]);
    expect(menuItems(logic, ambient, "orders")).toEqual([
      { key: "year", label: "Year" },
      { key: "alpha", label: "A-Z" }
    ]);
    expect(menuItems(logic, ambient, "groupers")).toEqual([
      { key: "year", label: "Year" },
      { key: "genre", label: "Genre" }
    ]);
  });
});

describe("view request", () => {
  // One screen sends the active Preset's set and sequence with branches and
  // the chosen grouper.
  test("uses the Preset set and sequence with branches and groupers", () => {
    expect(viewRequest(presets["shelf"]["ambient"], { grouper: "genre" })).toEqual({
      set: { filter: "owned" },
      sequence: { order: "alpha", reverse: false },
      branches: ROW_BRANCHES,
      groupers: ["genre"]
    });
  });

  // A focused entity read asks for the whole entity object and no groupers.
  test("a focus read selects one entity with branches [[]]", () => {
    expect(entityViewRequest("album", "Artist - Alpha")).toEqual({
      set: { media: "album", id: "Artist - Alpha" },
      branches: [[]]
    });
  });

  // The filter menu narrows the set. The group selection stays out of the
  // request so the same response carries the full sidebar.
  test("applies the filter, order, reverse, and group selection", () => {
    expect(
      viewRequest(presets["shelf"]["ambient"], {
        filter: "recent",
        order: "year",
        reverse: true,
        grouper: "genre",
        group: { key: "genre", val: "Rock" }
      })
    ).toEqual({
      set: { and: [{ filter: "owned" }, { filter: "recent" }] },
      sequence: { order: "year", reverse: true },
      branches: ROW_BRANCHES,
      groupers: ["genre"]
    });
  });

  // A shelf uses the cabinet order list when it declares none of its own.
  test("a cabinet order replaces the shelf sequence order", () => {
    const shelf = presets["shelf"]["recent"];
    const state = normalizePresetState(logic, shelf, { order: "year", reverse: true }, ["year"]);
    expect(state.order).toBe("year");
    expect(viewRequest(shelf, state).sequence).toEqual({ order: "year", reverse: true });
  });
  // A saved group filter survives only while the Grouper still lists the group.
  test("a stale group filter is dropped after a reload", () => {
    const preset = presets["shelf"]["ambient"];
    const state = {
      filter: "recent",
      order: "year",
      reverse: true,
      grouper: "genre",
      group: { key: "genre", val: "Noise" }
    };
    expect(normalizePresetState(logic, preset, state)).toEqual({
      filter: "recent",
      order: "year",
      reverse: true,
      grouper: "genre",
      group: null
    });
    expect(
      normalizePresetState(logic, preset, { ...state, group: { key: "genre", val: "Rock" } }).group
    ).toEqual({ key: "genre", val: "Rock" });
  });
});

describe("view response", () => {
  // Rows render from the response tree, so the grid needs no second request.
  test("maps rows from the tree", () => {
    const cards = cardsFromView(view);
    expect(cards[0]).toMatchObject({
      media: "album",
      id: "Artist - Alpha",
      title: "Alpha",
      artist: "Artist",
      total_tracks: 2
    });
    expect(cards[0].images?.main?.[0]?.address).toBe("abc");
  });

  // Groups resolve through the returned rows: positions index `targets`, and
  // the client keeps them so a group click filters the grid without another
  // request.
  test("groups carry counts and row positions", () => {
    const tree = groupTree(view);
    expect(tree).toEqual([
      {
        value: "Rock",
        label: "Rock",
        count: 1,
        indices: [1],
        children: [{ value: "2001", label: "2001", count: 1, indices: [1], children: undefined }]
      },
      { value: "Jazz", label: "Jazz", count: 1, indices: [0], children: undefined }
    ]);

    expect(groupIndices(tree, "Rock")).toEqual([1]);
    expect(groupIndices(tree, "Noise")).toBeNull();

    const cards = cardsFromView(view);
    expect(rowsForGroup(cards, tree, { key: "genre", val: "Rock" }).map((row) => row.id)).toEqual([
      "Artist - Zeta"
    ]);
    expect(rowsForGroup(cards, tree, null).map((row) => row.id)).toEqual([
      "Artist - Alpha",
      "Artist - Zeta"
    ]);
  });
});
