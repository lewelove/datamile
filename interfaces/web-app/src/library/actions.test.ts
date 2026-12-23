import { describe, expect, test } from "bun:test";
import { albumTargets, entityTargets } from "./actions.ts";

describe("action targets", () => {
  // One entity target defaults to the whole Entity.
  test("builds one target object with the requested steps", () => {
    expect(entityTargets("album", "A")).toEqual([{ media: "album", id: "A", steps: [] }]);
    expect(entityTargets("album", "A", ["tags", "album"])).toEqual([
      { media: "album", id: "A", steps: ["tags", "album"] }
    ]);
  });

  // A missing id sends no target at all.
  test("builds no target without an id", () => {
    expect(entityTargets("album", null)).toEqual([]);
    expect(albumTargets("A")).toEqual([{ media: "album", id: "A", steps: [] }]);
  });
});
