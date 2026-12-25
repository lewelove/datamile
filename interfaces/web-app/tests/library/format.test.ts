import { describe, expect, test } from "bun:test";
import { formatClock, formatDuration, formatMs, formatSeconds } from "../../src/library/format.ts";

describe("time formatting", () => {
  // Clock text must show whole minutes and two second digits; missing padding
  // or floor rounding would show the wrong time in the player bar and panel.
  test("formats clock seconds as minutes and seconds", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(5)).toBe("0:05");
    expect(formatClock(65)).toBe("1:05");
    expect(formatClock(125)).toBe("2:05");
  });

  // Missing or non-finite session seconds must give an empty string; a zero
  // fallback would show "0:00" for an unknown duration. Whole seconds floor.
  test("formats session seconds and keeps missing data empty", () => {
    expect(formatSeconds(null)).toBe("");
    expect(formatSeconds(Number.NaN)).toBe("");
    expect(formatSeconds(Number.POSITIVE_INFINITY)).toBe("");
    expect(formatSeconds(60)).toBe("1:00");
    expect(formatSeconds(61.9)).toBe("1:01");
  });

  // Duration strings must drop a zero hour field and a leading zero on the
  // first field; keeping them would show "0:01:05" where the UI expects
  // "1:05". An absent value must still read as zero time.
  test("normalizes duration strings", () => {
    expect(formatDuration(undefined)).toBe("0:00");
    expect(formatDuration("")).toBe("0:00");
    expect(formatDuration("0:00")).toBe("0:00");
    expect(formatDuration("1:05")).toBe("1:05");
    expect(formatDuration("0:01:05")).toBe("1:05");
    expect(formatDuration("1:02:03")).toBe("1:02:03");
  });

  // Millisecond totals must use hours only from one hour up; a fixed minute
  // form would show 61:01 for 3,661,000 ms instead of 1:01:01.
  test("formats milliseconds with hours when present", () => {
    expect(formatMs(0)).toBe("0:00");
    expect(formatMs(65_000)).toBe("1:05");
    expect(formatMs(3_661_000)).toBe("1:01:01");
  });
});
