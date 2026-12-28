import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { PLACEHOLDER, queueTrack } from "../../src/library/nowPlaying.ts";
import { applySavedState } from "../../src/library/persistence.svelte.ts";
import { ROW_BRANCHES, viewRequest } from "../../src/library/presets.ts";
import { sync } from "../../src/library/sync.svelte.ts";
import { ViewState } from "../../src/library/view.svelte.ts";
import { fakeStorage } from "../support/fixtures.ts";
import { resetCollection, resetNavigation, resetPlayer, resetSync } from "../support/app-state.ts";
import type {
  MpdPlayerSession,
  MpdSession,
  MpdSessionItem,
  PersistedState,
  PresetMap,
  SnapshotWire,
  ViewTree,
  WsMessage
} from "../../src/types.ts";

type ViewFrame = Extract<WsMessage, { type: "VIEW" }>;

const originalFetch = globalThis.fetch;
const originalConsoleError = console.error;

let sent: Record<string, unknown>[] = [];

function fakeSocket() {
  return {
    readyState: WebSocket.OPEN,
    send: (text: string) => {
      sent.push(JSON.parse(text) as Record<string, unknown>);
    },
    close: () => {}
  } as unknown as WebSocket;
}

function presets(): PresetMap {
  return {
    library: {
      all: {
        label: "All",
        predicate: { media: "album" },
        presets: [["filter", "f1"]]
      }
    },
    filter: {
      f1: { label: "F1", predicate: { filter: "owned" } }
    }
  };
}

function snapshot(overrides: Partial<SnapshotWire> = {}): SnapshotWire {
  return {
    revision: 1,
    media: ["album"],
    filters: ["owned"],
    orders: ["alpha"],
    facets: { genre: ["Rock"] },
    presets: presets(),
    actions: [],
    ...overrides
  };
}

function initMessage(overrides: Partial<SnapshotWire> = {}): WsMessage {
  return { type: "INIT", ...snapshot(overrides) };
}

function viewMessage(message: Omit<ViewFrame, "type">): WsMessage {
  return { type: "VIEW", ...message };
}

function sessionItem(overrides: Partial<MpdSessionItem> = {}): MpdSessionItem {
  return {
    id: 1,
    position: 0,
    path: "a/01.flac",
    duration: 60,
    tags: {},
    owners: [],
    ...overrides
  };
}

function session(overrides: Partial<MpdPlayerSession> = {}): MpdPlayerSession {
  return {
    state: "playing",
    volume: 80,
    repeat: false,
    random: false,
    single: "disabled",
    consume: false,
    crossfade: 0,
    elapsed: 0,
    duration: 60,
    current: null,
    items: [],
    ...overrides
  };
}

function sessions(mpd: MpdSession): WsMessage {
  return { type: "SESSIONS", revision: 2, mpd };
}

beforeEach(() => {
  sent = [];
  resetNavigation();
  resetPlayer();
  resetCollection();
  resetSync();
  sync._ws = fakeSocket();
});

afterEach(() => {
  resetSync();
  globalThis.fetch = originalFetch;
  console.error = originalConsoleError;
});

describe("grid View lifecycle", () => {
  // No frame leaves the socket before INIT, and every INIT sends the grid request.
  test("sends the composed grid request after INIT and none before", async () => {
    const view = new ViewState();

    sync.send({ type: "EARLY" });
    expect(sent).toEqual([]);

    await view.handleMessage(initMessage());
    expect(sent).toEqual([]);

    sync.isReady = true;
    await view.handleMessage(initMessage());
    expect(sent).toEqual([
      {
        type: "VIEW_REQUEST",
        view: "grid",
        predicate: { media: "album" },
        branches: { album: ROW_BRANCHES }
      },
      {
        type: "VIEW_REQUEST",
        view: "focus",
        predicate: false,
        branches: {}
      },
      {
        type: "VIEW_REQUEST",
        view: "queue",
        predicate: false,
        branches: { album: [[]] }
      },
      {
        type: "VIEW_REQUEST",
        view: "covers",
        predicate: { media: "album" },
        branches: { album: [["images", "main", 1, "address"]] }
      }
    ]);
  });

  // VIEW replaces the accepted document and deltas update it in arrival order.
  test("applies VIEW and VIEW_DELTA sections in order", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());

    const first = { media: "album", id: "A" };
    const second = { media: "album", id: "B" };
    await view.handleMessage(
      viewMessage({
        view: "grid",
        targets: [first, second],
        trees: {
          album: {
            A: { tags: { album: "Alpha" } },
            B: { tags: { album: "Beta" } }
          }
        },
        buckets: [{ facet: "genre", value: "Rock", targets: [first] }]
      })
    );

    expect(view.rows.map((row) => row.title)).toEqual(["Alpha", "Beta"]);
    expect(view.buckets.map((bucket) => bucket.value)).toEqual(["Rock"]);

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "grid",
      targets: [first],
      trees: { album: { A: { tags: { album: "Alpha 2" } } } },
      buckets: []
    });

    expect(view.rows.map((row) => row.title)).toEqual(["Alpha 2"]);
    expect(view.gridDocument.trees?.album?.B).toBeUndefined();
    expect(view.buckets).toEqual([]);

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "grid",
      trees: { album: { A: null } }
    });
    expect(view.gridDocument.trees).toEqual({});

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "grid",
      trees: { album: { A: { tags: { album: "Recovered" } } } }
    });
    expect(view.rows.map((row) => row.title)).toEqual(["Recovered"]);
  });

  // CONFIG_UPDATE fetches /api/init once and replaces the request only when it changed.
  test("revalidates after CONFIG_UPDATE and resends only a changed request", async () => {
    const initial = snapshot();
    const storage = fakeStorage(
      JSON.stringify({
        homeSubView: "libraries",
        activeLibrary: ["library", "all"],
        activePreset: ["library", "all"],
        presetStates: {
          "library/all": {
            filter: "f1",
            order: null,
            reverse: null,
            group: null,
            bucket: null
          }
        }
      })
    );
    const view = new ViewState(() => storage);
    applySavedState(view, storage);
    sync.isReady = true;
    await view.handleMessage({ type: "INIT", ...initial });

    const expected = viewRequest(
      initial.presets,
      initial.presets.library.all,
      {
        filter: "f1",
        order: null,
        reverse: null,
        group: null,
        bucket: { group: null, value: null }
      },
      initial.media
    );
    expect(sent[0]).toEqual({ type: "VIEW_REQUEST", view: "grid", ...expected });
    expect(sent.length).toBe(4);

    const urls: string[] = [];
    let nextSnapshot = snapshot({ revision: 2 });
    globalThis.fetch = (async (url: string | URL | Request) => {
      urls.push(String(url));
      return new Response(JSON.stringify(nextSnapshot), { status: 200 });
    }) as typeof fetch;

    await view.handleMessage({ type: "CONFIG_UPDATE", revision: 2 });
    expect(urls).toEqual(["/api/init"]);
    expect(sent.length).toBe(4);

    nextSnapshot = snapshot({
      revision: 3,
      presets: {
        library: {
          all: {
            label: "All",
            predicate: { media: "album" },
            presets: []
          }
        }
      }
    });
    await view.handleMessage({ type: "CONFIG_UPDATE", revision: 3 });
    expect(urls).toEqual(["/api/init", "/api/init"]);
    expect(sent.length).toBe(5);
    expect(sent[4]).toEqual({
      type: "VIEW_REQUEST",
      view: "grid",
      predicate: { media: "album" },
      branches: { album: ROW_BRANCHES }
    });
  });

  // An offline socket keeps the drawn grid and drops user actions until INIT.
  test("freezes the grid and drops actions while the socket is closed", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const target = { media: "album", id: "A" };
    await view.handleMessage(
      viewMessage({
        view: "grid",
        targets: [target],
        trees: { album: { A: { tags: { album: "Alpha" } } } }
      })
    );

    sync.isReady = false;
    view.setPresetFilter("f1");
    view.toggleSortOrder();
    expect(view.activeFilter).toBeNull();
    expect(view.activeReverse).toBeNull();
    expect(view.rows.map((row) => row.title)).toEqual(["Alpha"]);
    expect(sent.length).toBe(4);

    sync.isReady = true;
    await view.handleMessage(initMessage({ revision: 4 }));
    expect(sent.length).toBe(8);
    expect(sent[4]["type"]).toBe("VIEW_REQUEST");
    expect(sent[4]["view"]).toBe("grid");
    expect(view.rows.map((row) => row.title)).toEqual(["Alpha"]);
  });

  // A VIEW_ERROR keeps the accepted document, logs, and later frames recover in place.
  test("retains the grid on VIEW_ERROR and updates on a later frame", async () => {
    const view = new ViewState();
    sync.isReady = true;
    const urls: string[] = [];
    globalThis.fetch = (async (url: string | URL | Request) => {
      urls.push(String(url));
      return new Response(JSON.stringify(snapshot()), { status: 200 });
    }) as typeof fetch;

    await view.handleMessage(initMessage());
    const target = { media: "album", id: "A" };
    await view.handleMessage(
      viewMessage({
        view: "grid",
        targets: [target],
        trees: { album: { A: { tags: { album: "Alpha" } } } }
      })
    );

    const logged: unknown[][] = [];
    console.error = (...args: unknown[]) => {
      logged.push(args);
    };

    await view.handleMessage({ type: "VIEW_ERROR", view: "grid", error: "bad view" });
    expect(view.rows.map((row) => row.title)).toEqual(["Alpha"]);
    expect(logged.length).toBe(1);
    expect(String(logged[0][0])).toContain("bad view");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "grid",
      trees: { album: { A: { tags: { album: "Recovered" } } } }
    });
    expect(view.rows.map((row) => row.title)).toEqual(["Recovered"]);

    await view.handleMessage(
      viewMessage({
        view: "grid",
        targets: [{ media: "album", id: "B" }],
        trees: { album: { B: { tags: { album: "Beta" } } } }
      })
    );
    expect(view.rows.map((row) => row.title)).toEqual(["Beta"]);
    expect(urls.some((url) => url.includes("/api/view"))).toBe(false);
  });
});

function albumTree(id: string, title: string, trackTitle: string): ViewTree {
  return {
    id,
    location: { kind: "dir", path: `/music/${id}` },
    tags: { album: title, albumartist: "Artist" },
    info: { total_tracks: 1, total_discs: 1, duration_formatted: "1:00" },
    images: {
      main: [
        {
          address: `cover-${id}`,
          width: 1,
          height: 1,
          source: { file: { path: `/music/${id}/cover.png`, byte_size: 1, mtime: 1 } }
        }
      ]
    },
    nodes: {
      track: [
        {
          location: { kind: "file", path: `/music/${id}/01.flac`, byte_size: 1, mtime: 1 },
          tags: { title: trackTitle },
          info: {
            tracknumber: 1,
            discnumber: 1,
            duration_formatted: "1:00",
            duration_milliseconds: 60000
          }
        }
      ]
    }
  };
}

describe("focus and queue Views", () => {
  // The focus View switches from false to the focused entity and back on close.
  test("toggles the focus request and updates the drawer tree in place", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const focusRequests = () => sent.filter((frame) => frame["view"] === "focus");

    expect(focusRequests()).toEqual([
      { type: "VIEW_REQUEST", view: "focus", predicate: false, branches: {} }
    ]);

    await view.setFocus({ media: "album", id: "A" });
    expect(focusRequests().at(-1)).toEqual({
      type: "VIEW_REQUEST",
      view: "focus",
      predicate: { media: "album", id: "A" },
      branches: { album: [[]] }
    });

    await view.handleMessage(
      viewMessage({
        view: "focus",
        targets: [{ media: "album", id: "A" }],
        trees: { album: { A: albumTree("A", "Alpha", "Track A") } }
      })
    );
    expect(view.focusedAlbum?.album?.tags?.album).toBe("Alpha");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "focus",
      trees: { album: { A: albumTree("A", "Alpha 2", "Track A2") } }
    });
    expect(view.focusedAlbum?.album?.tags?.album).toBe("Alpha 2");
    expect(view.focusedAlbum?.album?.nodes?.track?.[0]?.tags?.title).toBe("Track A2");

    await view.closeFocus();
    expect(focusRequests().at(-1)).toEqual({
      type: "VIEW_REQUEST",
      view: "focus",
      predicate: false,
      branches: {}
    });
  });

  // Queue requests change only when the unique owned album set changes.
  test("builds the queue predicate from unique album owners and ignores reorders", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const queueRequests = () => sent.filter((frame) => frame["view"] === "queue");
    expect(queueRequests()).toEqual([
      { type: "VIEW_REQUEST", view: "queue", predicate: false, branches: { album: [[]] } }
    ]);

    const ownerA = [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }];
    const ownerB = [{ media: "album", id: "album-b", steps: ["nodes", "track", 1] }];
    const itemA = sessionItem({
      id: 1,
      position: 0,
      path: "a/01.flac",
      tags: { Title: ["Playback A"] },
      owners: ownerA
    });
    const itemB = sessionItem({
      id: 2,
      position: 1,
      path: "b/01.flac",
      tags: { Title: ["Playback B"] },
      owners: ownerB
    });

    await view.handleMessage(
      sessions(
        session({
          elapsed: 0,
          duration: 1,
          current: { position: 1, id: 2 },
          items: [itemA, itemB]
        })
      )
    );
    expect(queueRequests().at(-1)).toEqual({
      type: "VIEW_REQUEST",
      view: "queue",
      predicate: {
        or: [
          { media: "album", id: "album-a" },
          { media: "album", id: "album-b" }
        ]
      },
      branches: { album: [[]] }
    });
    const count = queueRequests().length;

    await view.handleMessage(
      sessions(
        session({
          current: { position: 0, id: 2 },
          items: [
            { ...itemB, position: 0 },
            { ...itemA, position: 1 }
          ]
        })
      )
    );
    expect(queueRequests().length).toBe(count);

    await view.handleMessage(
      sessions(
        session({
          current: { position: 0, id: 1 },
          items: [
            itemA,
            { ...itemB, owners: [{ media: "album", id: "album-b", steps: ["nodes", "track", 2] }] }
          ]
        })
      )
    );
    expect(queueRequests().length).toBe(count);

    await view.handleMessage(
      sessions(session({ state: "stopped", elapsed: 0, duration: null, items: [] }))
    );
    expect(queueRequests().at(-1)).toEqual({
      type: "VIEW_REQUEST",
      view: "queue",
      predicate: false,
      branches: { album: [[]] }
    });
  });

  // Queue rows join by the album owner pair. When a View delta removes an
  // owned row's tree, the row keeps empty Entity fields and its session
  // duration. A placeholder fallback would mark the owned row as unowned.
  test("joins queue rows to View trees and clears owned fields after tree removal", async () => {
    const view = new ViewState();
    sync.isReady = true;
    const urls: string[] = [];
    globalThis.fetch = (async (url: string | URL | Request) => {
      urls.push(String(url));
      return new Response("{}", { status: 200 });
    }) as typeof fetch;
    await view.handleMessage(initMessage());

    await view.handleMessage(
      viewMessage({
        view: "queue",
        targets: [
          { media: "album", id: "album-a" },
          { media: "album", id: "album-b" }
        ],
        trees: {
          album: {
            "album-a": albumTree("album-a", "Album A", "Real A1"),
            "album-b": albumTree("album-b", "Album B", "Real B1")
          }
        }
      })
    );

    const owned = sessionItem({
      id: 1,
      position: 0,
      path: "a/01.flac",
      duration: 60,
      tags: { Title: ["Playback A"], Artist: ["Playback Artist"] },
      owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
    });
    const unowned = sessionItem({
      id: 2,
      position: 1,
      path: "remote.mp3",
      duration: 61,
      tags: { Title: ["Remote title"], Artist: ["Remote artist"] }
    });
    const treeOf = (media: string, id: string) => view.entityTree(media, id);

    const joined = queueTrack(owned, 1, treeOf);
    expect(joined.title).toBe("Real A1");
    expect(joined.trackNo).toBe("1");
    expect(joined.albumId).toBe("album-a");
    expect(joined.duration).toBe("1:00");
    expect(joined.isActive).toBe(true);

    const fallback = queueTrack(unowned, null, treeOf);
    expect(fallback.title).toBe(PLACEHOLDER);
    expect(fallback.artist).toBe(PLACEHOLDER);
    expect(fallback.duration).toBe("1:01");
    expect(fallback.albumId).toBeNull();

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "queue",
      trees: { album: { "album-a": null } }
    });
    const removed = queueTrack(owned, 1, treeOf);
    expect(removed.title).toBe("");
    expect(removed.artist).toBe("");
    expect(removed.trackNo).toBe("");
    expect(removed.duration).toBe("1:00");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "queue",
      trees: {
        album: {
          "album-b": albumTree("album-b", "Album B", "Changed B1")
        }
      }
    });
    expect(view.entityTree("album", "album-b")?.nodes?.track?.[0]?.tags?.title).toBe("Changed B1");
    expect(urls.some((url) => url.includes("/api/view"))).toBe(false);
  });
});

function coverTree(address: string): ViewTree {
  return {
    images: {
      main: [
        {
          address,
          width: 1,
          height: 1,
          source: { file: { path: `/covers/${address}.png`, byte_size: 1, mtime: 1 } }
        }
      ]
    }
  };
}

describe("covers View and summary map", () => {
  // Covers selects every album when declared and uses predicate false otherwise.
  test("builds the covers request from the declared album media type", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage({ media: [], presets: {} }));
    const covers = sent.filter((frame) => frame["view"] === "covers");
    expect(covers).toEqual([
      {
        type: "VIEW_REQUEST",
        view: "covers",
        predicate: false,
        branches: {}
      }
    ]);
  });

  // Summary entries merge all four Views into one map object and leave when
  // no View holds the target. A merge that keeps a dropped View's tree would
  // leave stale Entity data visible.
  test("builds one summary map and drops entries no View holds", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const targetA = { media: "album", id: "A" };
    const targetB = { media: "album", id: "B" };
    const targetC = { media: "album", id: "C" };

    await view.handleMessage(
      viewMessage({
        view: "grid",
        targets: [targetA],
        trees: { album: { A: { tags: { album: "Grid A" } } } }
      })
    );
    await view.handleMessage(
      viewMessage({
        view: "focus",
        targets: [targetA],
        trees: { album: { A: albumTree("A", "Full A", "Track A") } }
      })
    );
    await view.handleMessage(
      viewMessage({
        view: "queue",
        targets: [targetB],
        trees: { album: { B: albumTree("B", "Queue B", "Track B") } }
      })
    );
    await view.handleMessage(
      viewMessage({
        view: "covers",
        targets: [targetA, targetB, targetC],
        trees: {
          album: {
            A: coverTree("cover-a"),
            B: coverTree("cover-b"),
            C: coverTree("cover-c")
          }
        }
      })
    );

    expect(view.entityTree("album", "A")?.tags?.album).toBe("Full A");
    expect(view.entityTree("album", "B")?.tags?.album).toBe("Queue B");
    expect(view.entityTree("album", "C")?.images?.main?.[0]?.address).toBe("cover-c");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "covers",
      trees: { album: { C: null } }
    });
    expect(view.entityTree("album", "C")).toBeNull();

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "focus",
      trees: { album: { A: null } }
    });
    expect(view.entityTree("album", "A")?.tags?.album).toBe("Grid A");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "grid",
      targets: []
    });
    expect(view.entityTree("album", "A")?.images?.main?.[0]?.address).toBe("cover-a");
    expect(view.entityTree("album", "B")?.tags?.album).toBe("Queue B");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "covers",
      targets: [targetB]
    });
    expect(view.entityTree("album", "A")).toBeNull();
    expect(view.entityTree("album", "B")?.tags?.album).toBe("Queue B");
  });

  // A session frame, a queue View, and a queue View delta must each change
  // what the summary lookup returns. A stale lookup would leave the panel and
  // queue on earlier trees after a reload.
  test("refreshes summary lookups after each View update", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());

    await view.handleMessage(
      sessions(
        session({
          elapsed: 0,
          duration: 60,
          current: { position: 0, id: 1 },
          items: [
            sessionItem({
              id: 1,
              position: 0,
              path: "/music/A/01.flac",
              duration: 60,
              owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
            })
          ]
        })
      )
    );

    await view.handleMessage(
      viewMessage({
        view: "queue",
        targets: [{ media: "album", id: "album-a" }],
        trees: {
          album: {
            "album-a": albumTree("album-a", "Album A", "Track A1")
          }
        }
      })
    );
    expect(view.summary["album:album-a"]?.tags?.album).toBe("Album A");
    expect(view.summary["album:album-a"]?.info?.total_tracks).toBe(1);
    expect(view.entityTree("album", "album-a")?.tags?.album).toBe("Album A");

    await view.handleMessage({
      type: "VIEW_DELTA",
      view: "queue",
      trees: {
        album: {
          "album-a": albumTree("album-a", "Album B", "Track B1")
        }
      }
    });
    expect(view.summary["album:album-a"]?.tags?.album).toBe("Album B");
    expect(view.entityTree("album", "album-a")?.tags?.album).toBe("Album B");
  });

  // CONFIG_UPDATE closes a removed focus media and filters queue and covers.
  test("filters removed media types on CONFIG_UPDATE", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage({ media: ["album", "book"] }));
    await view.setFocus({ media: "album", id: "A" });
    await view.handleMessage(
      sessions(
        session({
          elapsed: 0,
          duration: 1,
          current: { position: 0, id: 1 },
          items: [
            sessionItem({
              id: 1,
              path: "a/01.flac",
              tags: { Title: ["A"], Artist: ["Artist"] },
              owners: [{ media: "album", id: "album-a", steps: ["nodes", "track", 1] }]
            })
          ]
        })
      )
    );

    globalThis.fetch = (async () =>
      new Response(JSON.stringify(snapshot({ revision: 2, media: ["book"] })), {
        status: 200
      })) as unknown as typeof fetch;
    await view.handleMessage({ type: "CONFIG_UPDATE", revision: 2 });

    expect(view.focusedTarget).toBeNull();
    expect(view.focusedAlbum).toBeNull();
    const last = (viewId: string) => sent.filter((frame) => frame["view"] === viewId).at(-1);
    expect(last("grid")?.["branches"]).toEqual({ book: ROW_BRANCHES });
    expect(last("grid")?.["branches"]).not.toHaveProperty("album");
    expect(last("focus")).toMatchObject({ predicate: false, branches: {} });
    expect(last("queue")).toMatchObject({ predicate: false, branches: {} });
    expect(last("covers")).toMatchObject({ predicate: false, branches: {} });
  });

  // A projected tree that carries only info still enters the summary map.
  // A rank check that ignores info would drop it as partial data.
  test("includes info only trees in the summary map", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const target = { media: "album", id: "A" };

    await view.handleMessage(
      viewMessage({
        view: "queue",
        targets: [target],
        trees: { album: { A: { info: { total_tracks: 4 } } } }
      })
    );

    expect(view.summary["album:A"]?.info?.total_tracks).toBe(4);
    expect(view.entityTree("album", "A")?.info?.total_tracks).toBe(4);
  });

  // A projected tree that carries only nodes also enters the summary map.
  // A rank check that ignores nodes would drop track data from the drawer.
  test("includes nodes only trees in the summary map", async () => {
    const view = new ViewState();
    sync.isReady = true;
    await view.handleMessage(initMessage());
    const target = { media: "album", id: "B" };

    await view.handleMessage(
      viewMessage({
        view: "queue",
        targets: [target],
        trees: {
          album: {
            B: { nodes: { track: [{ tags: { title: "Only node" } }] } }
          }
        }
      })
    );

    expect(view.summary["album:B"]?.nodes?.track?.[0]?.tags?.title).toBe("Only node");
    expect(view.entityTree("album", "B")?.nodes?.track?.[0]?.tags?.title).toBe("Only node");
  });
});

describe("saved Preset state", () => {
  const groupedPresets: PresetMap = {
    library: {
      all: {
        label: "All",
        predicate: { media: "album" },
        presets: [
          ["group", "genre"],
          ["group", "year"]
        ]
      }
    },
    group: {
      genre: { label: "Genre", split: [{ facet: "genre" }] },
      year: { label: "Year", split: [{ facet: "year" }] }
    }
  };

  // The saved JSON carries the selected group option and applied bucket under
  // group and bucket, so a reload restores both values.
  test("saves group and bucket keys and restores them from browser storage", async () => {
    const storage = fakeStorage(
      JSON.stringify({
        activeLibrary: ["library", "all"],
        activePreset: ["library", "all"],
        presetStates: {
          "library/all": {
            filter: null,
            order: null,
            reverse: null,
            group: "genre",
            bucket: { group: "genre", value: "Rock" }
          }
        }
      })
    );
    const view = new ViewState(() => storage);
    applySavedState(view, storage);
    sync.isReady = true;

    await view.handleMessage(
      initMessage({
        presets: groupedPresets,
        facets: { genre: ["Rock", "Jazz"], year: ["2001"] }
      })
    );

    expect(view.activeSidebarGroup).toBe("genre");
    expect(view.activeBucket).toEqual({ group: "genre", value: "Rock" });

    view.persistState();
    const saved = JSON.parse(storage.value ?? "null") as {
      presetStates?: Record<string, Record<string, unknown>>;
    };
    expect(saved.presetStates?.["library/all"]).toEqual({
      filter: null,
      order: null,
      reverse: null,
      group: "genre",
      bucket: { group: "genre", value: "Rock" }
    });
  });

  // A saved Preset state with an object group value loads as no group and no
  // bucket, and the next save writes the current shape.
  test("loads an object group value as no group or bucket", async () => {
    const legacyState = {
      activeLibrary: ["library", "all"],
      activePreset: ["library", "all"],
      presetStates: {
        "library/all": {
          filter: null,
          order: null,
          reverse: null,
          group: { key: "genre", val: "Rock" }
        },
        "library/other": {
          filter: null,
          order: null,
          reverse: null,
          group: { key: "year", val: "2001" }
        }
      }
    } as unknown as PersistedState;
    const storage = fakeStorage(JSON.stringify(legacyState));
    const view = new ViewState(() => storage);
    applySavedState(view, storage);
    sync.isReady = true;

    await view.handleMessage(
      initMessage({
        presets: groupedPresets,
        facets: { genre: ["Rock"], year: ["2001"] }
      })
    );

    expect(view.activeSidebarGroup).toBeNull();
    expect(view.activeBucket).toEqual({ group: null, value: null });

    view.persistState();
    const saved = JSON.parse(storage.value ?? "null") as {
      presetStates?: Record<string, Record<string, unknown>>;
    };
    expect(saved.presetStates).toEqual({
      "library/all": {
        filter: null,
        order: null,
        reverse: null,
        group: null,
        bucket: { group: null, value: null }
      },
      "library/other": {
        filter: null,
        order: null,
        reverse: null,
        group: null,
        bucket: null
      }
    });
  });
});

// A session delta with a wrong base closes the socket so reconnect gets a
// fresh INIT and full SESSIONS frame.
test("closes the socket on a session delta with the wrong base", async () => {
  const view = new ViewState();
  let closed = false;
  sync._ws = {
    readyState: WebSocket.OPEN,
    send: () => {},
    close: () => {
      closed = true;
    }
  } as unknown as WebSocket;
  sync.isReady = true;

  await view.handleMessage({ type: "SESSIONS", revision: 1, mpd: session() });
  await view.handleMessage({
    type: "SESSIONS_DELTA",
    base: 2,
    revision: 3,
    mpd: { volume: 50 }
  });

  expect(closed).toBe(true);
});
