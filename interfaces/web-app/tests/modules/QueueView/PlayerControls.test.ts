import { beforeEach, expect, test } from "bun:test";
import { render } from "svelte/server";
import PlayerControls from "../../../src/modules/QueueView/PlayerControls.svelte";
import { collection } from "../../../src/library/collection.svelte.ts";
import { applySession } from "../../../src/modules/player.svelte.ts";
import { emptyMpdSession } from "../../support/fixtures.ts";
import { resetCollection, resetPlayer } from "../../support/app-state.ts";

beforeEach(() => {
  resetPlayer();
  resetCollection();
});

// Without MPD state the whole control bar stays hidden, so no button can call
// an Action against a disabled player. Removing the MPD guard renders dead
// buttons that post to an Action with no player behind it.
test("hides the player controls when MPD is off", () => {
  collection.actions = ["toggle_pause", "next", "previous"];
  const { body } = render(PlayerControls);
  expect(body).not.toContain("Toggle Play");
  expect(body).not.toContain("Next");
  expect(body).not.toContain("Previous");
});

// Each button appears only when the snapshot declares its Action; a missing
// Action leaves no dead control. Dropping this guard shows buttons whose
// Action call fails at the daemon.
test("hides controls whose Action is undeclared", () => {
  applySession(emptyMpdSession(), 1, 0);
  collection.actions = ["toggle_pause"];
  const { body } = render(PlayerControls);
  expect(body).toContain("Toggle Play");
  expect(body).not.toContain("Next");
  expect(body).not.toContain("Previous");
});

// All three buttons render when their Actions are declared and MPD is on, so
// each transport Control reaches its Action name.
test("shows declared transport controls with MPD", () => {
  applySession(emptyMpdSession(), 1, 0);
  collection.actions = ["toggle_pause", "next", "previous"];
  const { body } = render(PlayerControls);
  expect(body).toContain("Toggle Play");
  expect(body).toContain("Next");
  expect(body).toContain("Previous");
});
