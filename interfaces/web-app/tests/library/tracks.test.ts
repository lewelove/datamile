import { describe, expect, test } from "bun:test";
import { trackDiscNumber, trackDiscOption } from "../../src/library/tracks.ts";
import type { TrackNode } from "../../src/types.ts";

function track(info?: TrackNode["info"]): TrackNode {
  return { tags: { title: "Track" }, info };
}

describe("track disc fields", () => {
  // The disc number and option text come from track info. A digit string keeps
  // its own text in the Action option.
  // This catches a reader that loses the option text or reads tags instead.
  test("reads the disc number and option text from info", () => {
    expect(trackDiscNumber(track({ discnumber: 2 }))).toBe(2);
    expect(trackDiscOption(track({ discnumber: 2 }))).toBe("2");
    expect(trackDiscOption(track({ discnumber: "02" }))).toBe("02");
    expect(trackDiscNumber(track({ discnumber: "02" }))).toBe(2);
  });

  // An absent info field falls back to disc 1. A negative, fractional, or
  // out-of-range value reads as absent under the Info number rule.
  // This catches a weak number reader that shows invalid numbers.
  test("defaults an absent disc number to one", () => {
    expect(trackDiscNumber(track())).toBe(1);
    expect(trackDiscOption(track())).toBe("1");
    expect(trackDiscNumber(null)).toBe(1);
    expect(trackDiscOption(null)).toBe("1");
    expect(trackDiscNumber(track({ discnumber: -2 }))).toBe(1);
    expect(trackDiscNumber(track({ discnumber: 1.5 }))).toBe(1);
    expect(trackDiscNumber(track({ discnumber: "9223372036854775808" }))).toBe(1);
  });
});
