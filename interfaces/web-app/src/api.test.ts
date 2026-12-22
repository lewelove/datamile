import { describe, expect, test } from "bun:test";
import { executeAction, imageUrl, postView, updateMedia } from "./api.ts";
import { albumTargets, entityTargets } from "./library/actions.ts";

describe("imageUrl", () => {
  // The grid key is the browser bitmap cache key and the daemon file name at
  // the same time. A missing `cache=true` there leaves the disk cache cold, so
  // every reload renders every cover again.
  test("a grid derivative asks for a size, a filter and the disk cache", () => {
    expect(imageUrl("abc", { size: 200, filter: "lanczos", cache: "disk" })).toBe(
      "/api/images/abc.bmp?size=200&filter=lanczos&cache=true"
    );
  });

  // A drawer cover is viewport-sized, so one file per width the window happened
  // to have would pile up. No `cache` parameter keeps the render in memory.
  test("a drawer derivative asks for a size and a filter, and never for the cache", () => {
    expect(imageUrl("abc", { size: 512, filter: "catmullrom" })).toBe(
      "/api/images/abc.bmp?size=512&filter=catmullrom"
    );
  });

  // The queue shows the master as it is. Any query parameter would make the
  // daemon resize or store a master-sized copy.
  test("the queue cover asks for the master pixels and adds no query", () => {
    expect(imageUrl("abc")).toBe("/api/images/abc.bmp");
  });

  // An album without artwork has no address. An empty URL is what the views
  // test for before they render a cover.
  test("an empty address builds no URL", () => {
    expect(imageUrl("")).toBe("");
  });
});

/** One captured `POST /api/x` body. */
interface Posted {
  url: string;
  body: unknown;
}

/** Replaces `fetch` for one call and returns the body it posted. */
async function captureAction(run: () => Promise<unknown>): Promise<Posted[]> {
  const posted: Posted[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (url: string | URL | Request, init?: RequestInit) => {
    posted.push({
      url: String(url),
      body: JSON.parse(String(init?.body))
    });
    return new Response(JSON.stringify({ status: "ok" }), { status: 200 });
  }) as typeof fetch;

  try {
    await run();
  } finally {
    globalThis.fetch = original;
  }

  return posted;
}

describe("postView", () => {
  // The View endpoint receives the Preset set and sequence with branches and
  // groupers in one request.
  test("posts the View request and returns the response", async () => {
    const posted: Posted[] = [];
    const original = globalThis.fetch;
    globalThis.fetch = (async (url: string | URL | Request, init?: RequestInit) => {
      posted.push({ url: String(url), body: JSON.parse(String(init?.body)) });
      return new Response(JSON.stringify({ targets: [{ media: "album", id: "A" }] }), {
        status: 200
      });
    }) as typeof fetch;

    try {
      const request = {
        set: { filter: "owned" },
        sequence: { order: "alpha", reverse: false },
        groupers: ["genre"],
        branches: [["tags"]]
      };
      const response = await postView(request);
      expect(posted).toEqual([{ url: "/api/view", body: request }]);
      expect(response.targets).toEqual([{ media: "album", id: "A" }]);
    } finally {
      globalThis.fetch = original;
    }
  });

  // A rejected View request throws the daemon error instead of rendering a
  // stale screen as the answer.
  test("throws the daemon error text on a rejected request", async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () =>
      new Response(JSON.stringify({ error: "groupers[0]: unknown grouper 'x'" }), {
        status: 400
      })) as unknown as typeof fetch;

    try {
      await expect(postView({})).rejects.toThrow("unknown grouper");
    } finally {
      globalThis.fetch = original;
    }
  });
});

describe("rejected requests", () => {
  // A missing Action returns a 404 with an error body. The caller must enter
  // its catch path instead of treating the error object as a success value.
  test("executeAction throws the daemon error text", async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () =>
      new Response(JSON.stringify({ error: "Action 'missing' is not registered." }), {
        status: 404
      })) as unknown as typeof fetch;

    try {
      await expect(executeAction("missing")).rejects.toThrow("Action 'missing' is not registered.");
    } finally {
      globalThis.fetch = original;
    }
  });

  // A failed media update must reject instead of returning the error body.
  test("updateMedia throws the daemon error text", async () => {
    const original = globalThis.fetch;
    globalThis.fetch = (async () =>
      new Response(JSON.stringify({ error: "Media 'album' not found" }), {
        status: 404
      })) as unknown as typeof fetch;

    try {
      await expect(updateMedia("album", "missing")).rejects.toThrow("Media 'album' not found");
    } finally {
      globalThis.fetch = original;
    }
  });
});

describe("executeAction", () => {
  // One click sends one target object with its steps and the action options.
  test("posts the action name, target objects and options", async () => {
    const posted = await captureAction(() =>
      executeAction("open_terminal", albumTargets("A"), ["-f"])
    );

    expect(posted).toEqual([
      {
        url: "/api/x",
        body: {
          name: "open_terminal",
          targets: [{ media: "album", id: "A", steps: [] }],
          options: ["-f"],
          execute: true
        }
      }
    ]);
  });

  // One entity target defaults to the whole Entity, and a missing id sends no
  // target at all.
  test("builds one target object or none", () => {
    expect(entityTargets("album", "A")).toEqual([{ media: "album", id: "A", steps: [] }]);
    expect(entityTargets("album", "A", ["tags", "album"])).toEqual([
      { media: "album", id: "A", steps: ["tags", "album"] }
    ]);
    expect(entityTargets("album", null)).toEqual([]);
  });

  // A targetless action sends an empty target list and `null` options, which
  // is the shape the request type accepts.
  test("defaults to no targets and null options", async () => {
    const posted = await captureAction(() => executeAction("open_config_in_terminal"));

    expect(posted).toEqual([
      {
        url: "/api/x",
        body: {
          name: "open_config_in_terminal",
          targets: [],
          options: null,
          execute: true
        }
      }
    ]);
  });
});
