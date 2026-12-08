import { describe, expect, test } from "bun:test";
import { actionDescription, actionLabel, hasAction } from "./actions.ts";
import type { ActionMap } from "../types.ts";

const actions: ActionMap = {
  open_config_in_terminal: {
    label: "Open Config in Terminal",
    description: "Open terminal inside the config directory"
  },
  open_terminal: { label: "Open Album Terminal" },
  bare: {}
};

describe("hasAction", () => {
  // A declared action is present, whatever its label.
  test("a declared name is present", () => {
    expect(hasAction(actions, "open_config_in_terminal")).toBe(true);
  });

  // A label is optional, so an empty definition still names a real action.
  test("an action with no label is still present", () => {
    expect(hasAction(actions, "bare")).toBe(true);
  });

  // A name the config never declared must not render a control.
  test("an undeclared name is absent", () => {
    expect(hasAction(actions, "missing")).toBe(false);
  });
});

describe("actionLabel", () => {
  // The configured label is what a control shows on hover.
  test("returns the configured label", () => {
    expect(actionLabel(actions, "open_terminal")).toBe("Open Album Terminal");
  });

  // A missing label returns null, so the caller can show its own fallback.
  test("returns null when no label is configured", () => {
    expect(actionLabel(actions, "bare")).toBeNull();
  });

  // An unknown action has no label, so a caller never reads a stale value.
  test("returns null for an undeclared action", () => {
    expect(actionLabel(actions, "missing")).toBeNull();
  });
});

describe("actionDescription", () => {
  // The configured description is the second line a client may show.
  test("returns the configured description", () => {
    expect(actionDescription(actions, "open_config_in_terminal")).toBe(
      "Open terminal inside the config directory"
    );
  });

  // A missing description returns null, not an empty string.
  test("returns null when no description is configured", () => {
    expect(actionDescription(actions, "open_terminal")).toBeNull();
  });
});
