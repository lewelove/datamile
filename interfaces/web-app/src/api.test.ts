import { describe, expect, test } from "bun:test";
import { imageUrl } from "./api.ts";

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
