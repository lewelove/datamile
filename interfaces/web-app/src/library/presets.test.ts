import { describe, expect, test } from "bun:test";
import {
  ROW_BRANCHES,
  asPresetRef,
  bucketIndices,
  bucketTree,
  cardsFromView,
  containerChildren,
  entityViewRequest,
  menuItems,
  normalizePresetState,
  presetLabel,
  presetsFromMessage,
  presetsWithRole,
  rowsForBucket,
  viewRequest
} from "./presets.ts";
import type { PresetMap, ViewResponse, WsMessage } from "../types.ts";

const presets: PresetMap = {
  library: {
    all: {
      label: "All",
      predicate: { media: "album" },
      sequence: { order: "alpha" },
      presets: [
        ["filter", "main_library"],
        ["filter", "recent"],
        ["order", "default"],
        ["order", "az"],
        ["group", "genre"],
        ["group", "artist_year"],
        ["action", "play"]
      ]
    }
  },
  filter: {
    main_library: { label: "Main Library", predicate: { filter: "owned" } },
    recent: { label: "Recent", predicate: { filter: "recent" } }
  },
  order: {
    default: { label: "Default", sequence: { order: "default" } },
    az: { label: "A-Z", sequence: { order: "az" } }
  },
  group: {
    genre: { label: "Genre", split: [{ facet: "genre" }] },
    artist_year: {
      label: "Artist / Year",
      split: [{ facet: "artist_tree" }, { facet: "year" }]
    }
  },
  action: {
    play: {
      label: "Play",
      description: "Replace the queue",
      action: "play"
    }
  },
  cabinet: {
    music: {
      label: "Music",
      presets: [
        ["library", "all"],
        ["order", "az"]
      ]
    }
  }
};

const view: ViewResponse = {
  targets: [
    { media: "album", id: "Artist - Alpha" },
    { media: "album", id: "Artist - Zeta" }
  ],
  trees: {
    album: {
      "Artist - Alpha": {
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
      },
      "Artist - Zeta": { tags: { album: "Zeta", albumartist: "Artist" } }
    }
  },
  buckets: [
    {
      facet: "genre",
      value: "Rock",
      targets: [{ media: "album", id: "Artist - Zeta" }]
    },
    {
      facet: "genre",
      value: "Jazz",
      targets: [{ media: "album", id: "Artist - Alpha" }]
    }
  ]
};

describe("presets from the wire", () => {
  // INIT and LOGIC_UPDATE both carry the snapshot Preset map.
  test("reads and replaces presets from snapshot frames", () => {
    const init: WsMessage = {
      type: "INIT",
      revision: 1,
      media: ["album"],
      filters: [],
      orders: [],
      facets: {},
      presets,
      actions: ["play"],
      ui_state: {}
    };
    expect(presetsFromMessage(init)).toEqual(presets);

    const next: PresetMap = { shelf: { fresh: { label: "Fresh" } } };
    const update: WsMessage = {
      type: "LOGIC_UPDATE",
      revision: 2,
      media: ["album"],
      filters: [],
      orders: [],
      facets: {},
      presets: next,
      actions: [],
      ui_state: {}
    };
    expect(presetsFromMessage(update)).toEqual(next);
  });
});

describe("preset navigation and menus", () => {
  // A container renders its child references in declared order.
  test("container children keep the declared order", () => {
    expect(containerChildren(presets, ["library", "all"]).map((entry) => entry.label)).toEqual([
      "Main Library",
      "Recent",
      "Default",
      "A-Z",
      "Genre",
      "Artist / Year",
      "Play"
    ]);
  });

  // The role menus list child Presets in declared order with Preset labels.
  test("menus keep the declared option order and role", () => {
    const all = presets.library.all;
    expect(menuItems(presets, all, "filter")).toEqual([
      { key: "main_library", label: "Main Library" },
      { key: "recent", label: "Recent" }
    ]);
    expect(menuItems(presets, all, "order")).toEqual([
      { key: "default", label: "Default" },
      { key: "az", label: "A-Z" }
    ]);
    expect(menuItems(presets, all, "group")).toEqual([
      { key: "genre", label: "Genre" },
      { key: "artist_year", label: "Artist / Year" }
    ]);
    expect(menuItems(presets, all, "action")).toEqual([{ key: "play", label: "Play" }]);
  });

  // Presets of one role keep their wire order, and a label falls back to name.
  test("role lists and labels fall back to the name", () => {
    expect(presetsWithRole(presets, "library").map((entry) => entry.ref)).toEqual([
      ["library", "all"]
    ]);
    expect(presetLabel("untitled", {})).toBe("untitled");
    expect(asPresetRef(["library", "all"])).toEqual(["library", "all"]);
    expect(asPresetRef("all")).toBeNull();
  });
});

describe("view request composition", () => {
  // A screen uses its base values and the chosen role option values.
  test("composes base predicate, chosen filter, order, reverse, and split", () => {
    expect(
      viewRequest(presets, presets.library.all, {
        filter: "recent",
        order: "az",
        reverse: true,
        grouper: "artist_year",
        group: { key: "artist_year", val: "Artist" }
      })
    ).toEqual({
      predicate: { and: [{ media: "album" }, { filter: "recent" }] },
      sequence: { order: "az", reverse: true },
      split: [{ facet: "artist_tree" }, { facet: "year" }],
      branches: ROW_BRANCHES
    });
  });

  // A filter option without a base predicate stands alone.
  test("uses a filter predicate directly when the screen has no base", () => {
    expect(viewRequest(presets, { presets: [["filter", "recent"]] }, { filter: "recent" })).toEqual(
      {
        predicate: { filter: "recent" },
        branches: ROW_BRANCHES
      }
    );
  });

  // A screen with no declared query leaves predicate and sequence absent.
  test("omits undeclared base fields and keeps the declared reverse flag", () => {
    expect(viewRequest(presets, {}, {})).toEqual({ branches: ROW_BRANCHES });
    expect(viewRequest(presets, { sequence: { reverse: true } }, {})).toEqual({
      sequence: { reverse: true },
      branches: ROW_BRANCHES
    });
  });

  // A chosen order option replaces the sequence with its own reverse flag.
  test("chosen order keeps its declared sequence and reverse", () => {
    const withReverse: PresetMap = {
      ...presets,
      order: {
        ...presets.order,
        reversed: { label: "Reversed", sequence: { order: "az", reverse: true } }
      },
      library: {
        all: {
          ...presets.library.all,
          presets: [...(presets.library.all.presets ?? []), ["order", "reversed"]]
        }
      }
    };
    expect(viewRequest(withReverse, withReverse.library.all, { order: "reversed" })).toEqual({
      predicate: { media: "album" },
      sequence: { order: "az", reverse: true },
      branches: ROW_BRANCHES
    });
    expect(
      viewRequest(withReverse, withReverse.library.all, {
        order: "reversed",
        reverse: false
      })
    ).toEqual({
      predicate: { media: "album" },
      sequence: { order: "az", reverse: false },
      branches: ROW_BRANCHES
    });
  });

  // A focused entity read uses the target predicate and one empty branch.
  test("a focus read selects one entity with branches [[]]", () => {
    expect(entityViewRequest("album", "Artist - Alpha")).toEqual({
      predicate: { media: "album", id: "Artist - Alpha" },
      branches: [[]]
    });
  });

  // A saved selection survives only while its role reference and facet value exist.
  test("normalizePresetState drops stale options and group values", () => {
    const snapshot = {
      presets,
      facets: { genre: ["Jazz", "Rock"], artist_tree: ["Artist"], year: ["2001", "2002"] },
      orders: ["default", "az"]
    };
    expect(
      normalizePresetState(snapshot, presets.library.all, {
        filter: "recent",
        order: "az",
        reverse: true,
        grouper: "genre",
        group: { key: "genre", val: "Rock" }
      })
    ).toEqual({
      filter: "recent",
      order: "az",
      reverse: true,
      grouper: "genre",
      group: { key: "genre", val: "Rock" }
    });

    expect(
      normalizePresetState(snapshot, presets.library.all, {
        filter: "missing",
        order: "missing",
        grouper: "genre",
        group: { key: "genre", val: "Missing" }
      })
    ).toEqual({
      filter: null,
      order: null,
      reverse: undefined,
      grouper: "genre",
      group: null
    });
  });
});

describe("view response", () => {
  // Cards read tags, images, and objects from the target's tree entry.
  test("maps targets from the trees section", () => {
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

  // Buckets become a sidebar tree with positions in the target list.
  test("buckets map targets to positions and filter rows in target order", () => {
    const tree = bucketTree(view);
    expect(tree.map((bucket) => ({ value: bucket.value, indices: bucket.indices }))).toEqual([
      { value: "Rock", indices: [1] },
      { value: "Jazz", indices: [0] }
    ]);
    expect(bucketIndices(tree, "Jazz")).toEqual([0]);
    expect(bucketIndices(tree, "Noise")).toBeNull();

    const cards = cardsFromView(view);
    expect(rowsForBucket(cards, tree, { key: "genre", val: "Rock" }).map((row) => row.id)).toEqual([
      "Artist - Zeta"
    ]);
    expect(rowsForBucket(cards, tree, null).map((row) => row.id)).toEqual([
      "Artist - Alpha",
      "Artist - Zeta"
    ]);
  });

  // Nested buckets keep their children and positions relative to the target list.
  test("nested buckets carry child buckets", () => {
    const nested: ViewResponse = {
      ...view,
      buckets: [
        {
          facet: "genre",
          value: "Jazz",
          targets: [
            { media: "album", id: "Artist - Alpha" },
            { media: "album", id: "Artist - Zeta" }
          ],
          buckets: [
            {
              facet: "year",
              value: "2001",
              targets: [{ media: "album", id: "Artist - Zeta" }]
            }
          ]
        }
      ]
    };
    const tree = bucketTree(nested);
    expect(tree[0].indices).toEqual([0, 1]);
    expect(tree[0].children?.[0].value).toBe("2001");
    expect(tree[0].children?.[0].indices).toEqual([1]);
  });
});
