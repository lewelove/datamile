import { sync } from "./sync.svelte.ts";
import { prewarmer } from "./prewarmer.svelte.ts";
import { applySavedState } from "./persistence.svelte.ts";
import { view } from "./view.svelte.ts";
import { initColors } from "../colors.svelte.ts";

export function initApp() {
  applySavedState(view);
  prewarmer.pruneTextures();

  initColors();
  sync.connect();
}
