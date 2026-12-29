import { collection } from "../../src/library/collection.svelte.ts";
import { sync } from "../../src/library/sync.svelte.ts";
import { applySession } from "../../src/modules/player.svelte.ts";
import { nav } from "../../src/navigation.svelte.ts";

export function resetNavigation() {
  nav.activeTab = "home";
}

export function resetPlayer() {
  applySession({ state: "disabled" }, 0, 0);
}

export function resetCollection() {
  setCollectionActions([]);
}

export function setCollectionActions(actions: string[]) {
  collection.applySnapshot({
    revision: 0,
    media: [],
    filters: [],
    orders: [],
    facets: {},
    presets: {},
    actions
  });
}

export function resetSync() {
  sync.reset();
}
