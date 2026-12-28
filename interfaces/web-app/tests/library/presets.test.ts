import { describe, expect, test } from "bun:test";
import {
  ROW_BRANCHES,
  albumHeader,
  asPresetRef,
  bucketIndices,
  bucketTree,
  cardsFromView,
  containerChildren,
  coversViewRequest,
  entityArtist,
  entityTitle,
  entityViewRequest,
  focusViewRequest,
  gridBranches,
  menuItems,
  normalizePresetState,
  presetLabel,
  presetsFromMessage,
  presetsWithRole,
  queueViewRequest,
  rowsForBucket,
  viewRequest
} from "../../src/library/presets.ts";
import { tagText } from "../../src/library/fields.ts";
import type { PresetMap, ViewResponse, WsMessage } from "../../src/types.ts";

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
        info: {
          total_discs: 2,
          total_tracks: 2,
          duration_formatted: "3:00",
          virtual: true
        },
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
        objects: { colors: { foreground: "#ffffff", background: ["#000000"] } }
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
  // INIT carries the Preset map; other frames do not carry Presets directly.
  test("reads presets from INIT and ignores other frames", () => {
    const init: WsMessage = {
      type: "INIT",
      revision: 1,
      media: ["album"],
      filters: [],
      orders: [],
      facets: {},
      presets,
      actions: ["play"]
    };
    expect(presetsFromMessage(init)).toEqual(presets);

    expect(presetsFromMessage({ type: "CONFIG_UPDATE", revision: 2 })).toBeNull();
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
      viewRequest(
        presets,
        presets.library.all,
        {
          filter: "recent",
          order: "az",
          reverse: true,
          group: "artist_year",
          bucket: { group: "artist_year", value: "Artist" }
        },
        ["album", "book"]
      )
    ).toEqual({
      predicate: { and: [{ media: "album" }, { filter: "recent" }] },
      sequence: { order: "az", reverse: true },
      split: [{ facet: "artist_tree" }, { facet: "year" }],
      branches: { album: ROW_BRANCHES, book: ROW_BRANCHES }
    });
  });

  // A filter option without a base predicate stands alone.
  test("uses a filter predicate directly when the screen has no base", () => {
    expect(
      viewRequest(presets, { presets: [["filter", "recent"]] }, { filter: "recent" }, ["album"])
    ).toEqual({
      predicate: { filter: "recent" },
      branches: { album: ROW_BRANCHES }
    });
  });

  // A screen with no declared query leaves predicate and sequence absent.
  test("omits undeclared base fields and keeps the declared reverse flag", () => {
    expect(viewRequest(presets, {}, {}, ["album"])).toEqual({
      branches: { album: ROW_BRANCHES }
    });
    expect(viewRequest(presets, { sequence: { reverse: true } }, {}, ["album"])).toEqual({
      sequence: { reverse: true },
      branches: { album: ROW_BRANCHES }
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
    expect(
      viewRequest(withReverse, withReverse.library.all, { order: "reversed" }, ["album"])
    ).toEqual({
      predicate: { media: "album" },
      sequence: { order: "az", reverse: true },
      branches: { album: ROW_BRANCHES }
    });
    expect(
      viewRequest(
        withReverse,
        withReverse.library.all,
        {
          order: "reversed",
          reverse: false
        },
        ["album"]
      )
    ).toEqual({
      predicate: { media: "album" },
      sequence: { order: "az", reverse: false },
      branches: { album: ROW_BRANCHES }
    });
  });

  // The grid branch map covers every declared Media type with the row paths.
  test("grid branches map every declared Media type", () => {
    expect(gridBranches(["album", "book"])).toEqual({
      album: [["tags"], ["info"], ["images"], ["objects"]],
      book: [["tags"], ["info"], ["images"], ["objects"]]
    });
    expect(gridBranches([])).toEqual({});
  });

  // A focused entity read uses the target predicate and one Media-keyed branch.
  test("a focus read selects one entity with a Media branch", () => {
    expect(entityViewRequest("album", "Artist - Alpha")).toEqual({
      predicate: { media: "album", id: "Artist - Alpha" },
      branches: { album: [[]] }
    });
    expect(focusViewRequest(null, null)).toEqual({ predicate: false, branches: {} });
    expect(focusViewRequest("book", "Beta")).toEqual({
      predicate: { media: "book", id: "Beta" },
      branches: { book: [[]] }
    });
  });

  // Queue and covers branch maps name album only when it is declared.
  test("queue and covers use album branches only when album is declared", () => {
    expect(queueViewRequest([], ["album"])).toEqual({
      predicate: false,
      branches: { album: [[]] }
    });
    expect(queueViewRequest(["A"], ["album"])).toEqual({
      predicate: { or: [{ media: "album", id: "A" }] },
      branches: { album: [[]] }
    });
    expect(queueViewRequest([], ["book"])).toEqual({ predicate: false, branches: {} });
    expect(coversViewRequest(["album"])).toEqual({
      predicate: { media: "album" },
      branches: { album: [["images", "main", 1, "address"]] }
    });
    expect(coversViewRequest(["book"])).toEqual({ predicate: false, branches: {} });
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
        group: "genre",
        bucket: { group: "genre", value: "Rock" }
      })
    ).toEqual({
      filter: "recent",
      order: "az",
      reverse: true,
      group: "genre",
      bucket: { group: "genre", value: "Rock" }
    });

    expect(
      normalizePresetState(snapshot, presets.library.all, {
        filter: "missing",
        order: "missing",
        group: "genre",
        bucket: { group: "genre", value: "Missing" }
      })
    ).toEqual({
      filter: null,
      order: null,
      reverse: undefined,
      group: "genre",
      bucket: null
    });

    expect(normalizePresetState(snapshot, presets.library.all, { group: "missing" })).toEqual({
      filter: null,
      order: null,
      reverse: undefined,
      group: "genre",
      bucket: null
    });
  });
});

describe("view response", () => {
  // Cards read tags, info, images, and objects from the target's tree entry.
  test("maps targets from the trees section", () => {
    const cards = cardsFromView(view);
    expect(cards[0]).toMatchObject({
      media: "album",
      id: "Artist - Alpha",
      title: "Alpha",
      artist: "Artist",
      info: {
        total_discs: 2,
        total_tracks: 2,
        duration_formatted: "3:00",
        virtual: true
      },
      total_discs: 2,
      total_tracks: 2,
      duration_formatted: "3:00",
      virtual: true,
      colors: { foreground: "#ffffff", background: ["#000000"] }
    });
    expect(cards[0].images?.main?.[0]?.address).toBe("abc");
  });

  // The album drawer reads text fields from tags and counts and duration from
  // info. A null field reads as empty and uses the same fallback as an absent
  // field. This catches a drawer that reads the wrong field owner or prints
  // null text.
  test("reads album header fields from tags and info", () => {
    expect(
      albumHeader({
        tags: { album: "Album A", albumartist: "Artist A", date: "2001" },
        info: {
          total_discs: 2,
          total_tracks: 5,
          duration_formatted: "1:02:03",
          duration_milliseconds: 3723000,
          virtual: true
        }
      })
    ).toEqual({
      title: "Album A",
      artist: "Artist A",
      date: "2001",
      discCount: 2,
      trackCount: 5,
      duration: "1:02:03"
    });
    expect(albumHeader({ tags: null, info: null })).toEqual({
      title: "Untitled",
      artist: "Unknown",
      date: "",
      discCount: 1,
      trackCount: 0,
      duration: "--:--"
    });
  });

  // Tag fields render only scalar text. A null tree field or a list tag reads
  // as absent, so a stored null cannot show as text.
  test("reads text tags and null fields as empty", () => {
    expect(tagText({ album: ["Alpha", "Beta"] }, "album")).toBe("");
    expect(tagText({ album: null }, "album")).toBe("");
    expect(entityTitle(null, "fallback")).toBe("fallback");
    expect(entityArtist(null, "Unknown")).toBe("Unknown");

    const cards = cardsFromView({
      targets: [{ media: "album", id: "A" }],
      trees: {
        album: {
          A: {
            tags: null,
            info: null,
            objects: null
          }
        }
      }
    });
    expect(cards[0]).toMatchObject({
      title: "A",
      artist: "",
      total_discs: 1,
      total_tracks: 0,
      colors: null
    });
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
    expect(
      rowsForBucket(cards, tree, { group: "genre", value: "Rock" }).map((row) => row.id)
    ).toEqual(["Artist - Zeta"]);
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
